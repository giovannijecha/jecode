//! Both batch kinds drain all started workers and record results in source
//! order. Declared calls can have effects, so publish them as they finish.
use super::{
    Agent, Clock, Event, EventSink, Execution, Prepared, Stage, ToolCall, Value, scheduling::Batch,
};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    time::Instant,
};

impl Agent {
    pub(super) fn execute_batch(
        &mut self,
        kind: Batch,
        batch: &[Prepared<'_>],
        remaining: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<bool, String> {
        let clock = Clock::new();
        let ids = batch.iter().map(|item| item.call.id.clone()).collect();
        let (start, finish) = match kind {
            Batch::Automatic => (Stage::ReadBatch(ids), Stage::ReadBatchFinished),
            Batch::Declared => (Stage::ToolBatch(ids), Stage::ToolBatchFinished),
        };
        if let Err(error) = self.start_calls(start, batch, events) {
            for item in batch {
                self.cancel_calls(std::slice::from_ref(item.call));
            }
            self.cancel_calls(remaining);
            let _ = self.checkpoint(finish);
            return Err(error);
        }

        let running = self.collaboration.call();
        let mut published = Ok(());
        let mut results = run_workers(
            kind,
            batch,
            clock,
            &|item| {
                self.tools.execute_parsed(
                    self.modes.current(),
                    &item.call.name,
                    &item.arguments,
                    &self.cancellation,
                )
            },
            |index, outcome, timing| {
                // Mask copies at the receipt and event boundaries. Dependencies
                // and the provider error flag need the original result keys.
                outcome.change = outcome
                    .change
                    .take()
                    .map(|change| change.redacted(&self.redactor));
                // A failed display stops further events, not the durable receipts
                // of workers still draining. Preserve the first failure.
                let call = batch[index].call;
                let saved = self.save_declared(call, outcome, timing);
                if published.is_ok() {
                    published = saved.and_then(|()| self.show_declared(call, outcome, events));
                    if published.is_err() {
                        self.cancellation.cancel();
                    }
                }
            },
        );
        drop(running);

        // A failed save or display cannot undo a worker's effects. Keep every
        // returned result, even if a sibling requested cancellation.
        let mut succeeded = true;
        for (item, (outcome, timing)) in batch.iter().zip(&mut results) {
            let call = item.call;
            succeeded &= item.succeeded(&outcome.result);
            self.tool_result(call, &outcome.result);
            if let Some(timing) = timing.take() {
                self.record_tool_timing(call, timing);
            }
            if let Some(change) = &outcome.change {
                self.record_tool_change(call, change);
            }
        }
        let saved = self.checkpoint(finish);
        let done = published.and(saved).and_then(|()| {
            if kind == Batch::Automatic {
                for (item, (outcome, _)) in batch.iter().zip(&results) {
                    events.emit(self.finished_event(item.call, &outcome.result))?;
                }
            }
            self.emit_context(events)?;
            if self.cancellation.requested() {
                return Err("Operation cancelled".into());
            }
            Ok(())
        });
        if done.is_err() {
            self.cancel_calls(remaining);
        }
        done.map(|()| succeeded)
    }

    fn save_declared(
        &self,
        call: &ToolCall,
        outcome: &Execution,
        timing: &Value,
    ) -> Result<(), String> {
        if self.persistence.is_none() {
            return Ok(());
        }
        let receipt = Value::object([
            ("id", Value::string(self.redact(&call.id))),
            // Masking may change the keys needed to classify this call on recovery.
            (
                "failed",
                Value::Bool(crate::conversation::outcome::is_error(
                    &call.name,
                    &outcome.result,
                )),
            ),
            ("result", self.redactor.value(&outcome.result)),
            ("timing", timing.clone()),
            (
                "change",
                outcome
                    .change
                    .as_ref()
                    .map_or(Value::Null, |change| change.value()),
            ),
        ]);
        self.checkpoint(Stage::ToolBatchResult(receipt))
    }

    fn show_declared(
        &self,
        call: &ToolCall,
        outcome: &Execution,
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        if let Some(change) = &outcome.change {
            events.emit(Event::ToolChanged {
                id: self.redact(&call.id),
                change: change.clone(),
            })?;
        }
        events.emit(self.finished_event(call, &outcome.result))
    }
}

fn worker_failure(kind: Batch) -> Execution {
    if kind == Batch::Automatic {
        return Execution {
            result: Value::object([("error", Value::string("Tool worker failed unexpectedly"))]),
            change: None,
        };
    }
    Execution {
        result: Value::object([
            (
                "error",
                Value::string(
                    "Tool outcome is unknown: a worker failed unexpectedly. Check current state before deciding whether to run it again.",
                ),
            ),
            ("outcome", Value::string("unknown")),
        ]),
        change: None,
    }
}

/// Drain in completion order so a slow sibling cannot delay a durable receipt.
/// Only the controller touches persistence, events and the ordered result slots.
fn run_workers<T: Sync>(
    kind: Batch,
    batch: &[T],
    clock: Clock,
    execute: &(impl Fn(&T) -> Execution + Sync),
    mut publish: impl FnMut(usize, &mut Execution, &Value),
) -> Vec<(Execution, Option<Value>)> {
    let mut results = (0..batch.len()).map(|_| None).collect::<Vec<_>>();
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        for (index, call) in batch.iter().enumerate() {
            let tx = sender.clone();
            let start = std::thread::Builder::new().spawn_scoped(scope, move || {
                let executing = Instant::now();
                let result = catch_unwind(AssertUnwindSafe(|| execute(call)));
                let timing =
                    (result.is_ok() || kind == Batch::Declared).then(|| clock.finish(executing));
                let outcome = result.unwrap_or_else(|_| worker_failure(kind));
                let _ = tx.send((index, outcome, timing));
            });
            // Unlike a panic inside the tool, a failed spawn cannot have effects.
            // Keep draining siblings instead of unwinding the entire controller.
            if let Err(error) = start {
                let outcome = Execution {
                    result: Value::object([
                        (
                            "error",
                            Value::string(format!("Could not start tool worker: {error}")),
                        ),
                        ("outcome", Value::string("not_executed")),
                    ]),
                    change: None,
                };
                let _ = sender.send((index, outcome, None));
            }
        }
        drop(sender);
        for (index, mut outcome, timing) in receiver {
            if kind == Batch::Declared {
                publish(index, &mut outcome, timing.as_ref().unwrap_or(&Value::Null));
            }
            results[index] = Some((outcome, timing));
        }
    });
    results
        .into_iter()
        .map(|slot| slot.expect("each call has one outcome"))
        .collect()
}

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod tests;
