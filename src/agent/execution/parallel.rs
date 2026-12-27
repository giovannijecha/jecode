//! Parallel execution of eligible read-only calls, recording results in source order.
use super::{Agent, Clock, EventSink, Execution, Prepared, Stage, ToolCall, Value};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    time::Instant,
};

impl Agent {
    pub(super) fn execute_batch(
        &mut self,
        batch: &[Prepared<'_>],
        remaining: &[ToolCall],
        events: &mut impl EventSink,
    ) -> Result<(), String> {
        let clock = Clock::new();
        let ids = batch.iter().map(|item| item.call.id.clone()).collect();
        if let Err(error) = self.start_calls(Stage::ReadBatch(ids), batch, events) {
            for item in batch {
                self.cancel_calls(std::slice::from_ref(item.call));
            }
            self.cancel_calls(remaining);
            let _ = self.checkpoint(Stage::ReadBatchFinished);
            return Err(error);
        }

        let running = self.collaboration.call();
        let mut results = run_workers(batch, clock, &|item| {
            self.tools.execute_parsed(
                self.modes.current(),
                &item.call.name,
                &item.arguments,
                &self.cancellation,
            )
        });
        drop(running);

        for (item, (outcome, timing)) in batch.iter().zip(&mut results) {
            let call = item.call;
            self.tool_result(call, &outcome.result);
            if let Some(timing) = timing.take() {
                self.record_tool_timing(call, timing);
            }
        }
        let done = self.checkpoint(Stage::ReadBatchFinished).and_then(|()| {
            for (item, (outcome, _)) in batch.iter().zip(&results) {
                events.emit(self.finished_event(item.call, &outcome.result))?;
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
        done
    }
}

fn worker_failure() -> Execution {
    Execution {
        result: Value::object([("error", Value::string("Tool worker failed unexpectedly"))]),
        change: None,
    }
}

fn run_workers<T: Sync>(
    batch: &[T],
    clock: Clock,
    execute: &(impl Fn(&T) -> Execution + Sync),
) -> Vec<(Execution, Option<Value>)> {
    let mut results = (0..batch.len()).map(|_| None).collect::<Vec<_>>();
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        for (index, call) in batch.iter().enumerate() {
            let tx = sender.clone();
            let start = std::thread::Builder::new().spawn_scoped(scope, move || {
                let executing = Instant::now();
                let result = catch_unwind(AssertUnwindSafe(|| execute(call)));
                let timing = result.is_ok().then(|| clock.finish(executing));
                let outcome = result.unwrap_or_else(|_| worker_failure());
                let _ = tx.send((index, outcome, timing));
            });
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
        for (index, outcome, timing) in receiver {
            results[index] = Some((outcome, timing));
        }
    });
    results
        .into_iter()
        .map(|slot| slot.expect("each call has one outcome"))
        .collect()
}

#[cfg(test)]
mod tests;
