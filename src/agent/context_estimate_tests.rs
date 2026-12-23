use super::*;
use crate::attachments::{MARKER, Prompt};
use crate::backend::Usage;
use crate::context::{self, portable};
use crate::test_support::Directory;

fn agent(directory: &Directory) -> Agent {
    Agent::new(
        OpenRouter::fixture("http://127.0.0.1:1".into()),
        Tools::new(directory.path()).unwrap(),
    )
}

fn message(role: &str, content: &str) -> Value {
    Value::object([
        ("role", Value::string(role)),
        ("content", Value::string(content)),
    ])
}

fn image_receipt(image: &crate::attachments::Attachment) -> Value {
    let receipt = Value::object([
        ("view", Value::string("image")),
        ("attachment", image.value()),
    ]);
    message("tool", &receipt.encode())
}

fn image() -> crate::attachments::Attachment {
    let mut image = crate::attachments::tests::attachment("att-1-1-1", "shot.png", "image/png");
    image.width = Some(4);
    image.height = Some(3);
    image
}

#[test]
fn measured_history_uses_calibrated_growth_and_falls_back_without_density() {
    let directory = Directory::new();
    let mut agent = agent(&directory);
    agent
        .messages
        .lock()
        .unwrap()
        .push(message("user", "Inspect"));
    agent.context.observe(
        Some(&Usage {
            input_tokens: Some(1000),
            ..Usage::default()
        }),
        2,
    );
    agent.context.calibrate(6000);
    let appended = message("tool", &"new output ".repeat(1000));
    let size = appended.encode().len();
    agent.messages.lock().unwrap().push(appended);
    assert_eq!(agent.locked_estimate(), 1000 + size.div_ceil(6));
    agent.context.calibration = None;
    assert_eq!(agent.locked_estimate(), 1000 + size.div_ceil(4));
}

#[test]
fn tool_views_expire_from_context_budget_after_an_assistant_response() {
    let directory = Directory::new();
    let mut agent = agent(&directory);
    let image = image();
    let user = Prompt::new(MARKER.to_string(), vec![image.clone()]).message();
    let tool = image_receipt(&image);
    {
        let mut messages = agent.messages.lock().unwrap();
        messages.extend([user, tool]);
        let text_bytes = messages
            .iter()
            .map(|item| portable(item).encode().len())
            .sum::<usize>();
        assert_eq!(
            context::bytes_for(&messages, agent.client.inputs()),
            text_bytes + 170
        );
    }
    agent.context.observe(
        Some(&Usage {
            input_tokens: Some(500),
            ..Usage::default()
        }),
        3,
    );
    agent.context.calibrate(1000);
    agent
        .messages
        .lock()
        .unwrap()
        .push(message("user", "Compare the image"));
    assert!(agent.locked_estimate() >= 500);

    agent
        .messages
        .lock()
        .unwrap()
        .push(message("assistant", "I saw it"));
    let messages = agent.messages.lock().unwrap();
    let text_bytes = messages
        .iter()
        .map(|item| portable(item).encode().len())
        .sum::<usize>();
    assert_eq!(
        context::bytes_for(&messages, agent.client.inputs()),
        text_bytes + 85
    );
    // The measurement stays; only the retired 85-token view leaves it.
    assert_eq!(
        agent
            .context
            .measured_input(&messages, agent.client.inputs()),
        Some(500 - 85)
    );
    let growth = messages[3..]
        .iter()
        .map(|item| portable(item).encode().len())
        .sum::<usize>();
    let expected = 500 - 85 + agent.context.estimate_bytes(growth);
    drop(messages);
    assert_eq!(agent.locked_estimate(), expected);
}

#[test]
fn measured_growth_charges_only_active_tool_views_and_keeps_user_media() {
    let directory = Directory::new();
    let mut agent = agent(&directory);
    agent
        .messages
        .lock()
        .unwrap()
        .push(message("user", "Inspect"));
    agent.context.observe(
        Some(&Usage {
            input_tokens: Some(500),
            ..Usage::default()
        }),
        2,
    );
    let image = image();
    let tool = image_receipt(&image);
    let appended = [
        tool.clone(),
        message("assistant", "Viewed"),
        Prompt::new(MARKER.to_string(), vec![image]).message(),
        tool,
        message("user", "Compare both images"),
    ];
    agent.messages.lock().unwrap().extend(appended);
    let messages = agent.messages.lock().unwrap();
    let recent = &messages[agent.context.measured_end..];
    let text_bytes = recent
        .iter()
        .map(|item| portable(item).encode().len())
        .sum::<usize>();
    let isolated_bytes = recent
        .iter()
        .map(|item| context::bytes_for(std::slice::from_ref(item), agent.client.inputs()))
        .sum::<usize>();
    assert_eq!(isolated_bytes, text_bytes + 85 * 3);
    drop(messages);
    // The earlier tool view expired; the user image and latest tool view remain.
    assert_eq!(
        agent.locked_estimate(),
        500 + text_bytes.div_ceil(4) + 85 * 2
    );
}

#[test]
fn retained_tool_views_stay_in_the_context_budget() {
    let image = image();
    let messages = [
        image_receipt(&image),
        message("assistant", "Viewed"),
        image_receipt(&image),
    ];
    let text_bytes = messages
        .iter()
        .map(|item| portable(item).encode().len())
        .sum::<usize>();
    let expiring = crate::attachments::Inputs {
        image: Some(true),
        file: Some(true),
        retained_views: false,
    };
    let retained = crate::attachments::Inputs {
        retained_views: true,
        ..expiring
    };
    assert_eq!(context::bytes_for(&messages, expiring), text_bytes + 85);
    assert_eq!(context::bytes_for(&messages, retained), text_bytes + 85 * 2);
}

#[test]
fn measured_growth_retains_old_tool_view_and_charges_new_view_once() {
    let image = image();
    let first_view = image_receipt(&image);
    let mut messages = vec![
        message("system", "Agent"),
        message("user", "Inspect"),
        first_view.clone(),
    ];
    let mut measured = context::Context::default();
    measured.observe(
        Some(&Usage {
            input_tokens: Some(500),
            ..Usage::default()
        }),
        messages.len(),
    );
    measured.calibrate(1000);
    let expiring = crate::attachments::Inputs {
        image: Some(true),
        file: Some(true),
        retained_views: false,
    };
    let retained = crate::attachments::Inputs {
        retained_views: true,
        ..expiring
    };

    messages.push(message("assistant", "Viewed"));
    assert_eq!(measured.measured_input(&messages, expiring), Some(500 - 85));
    assert_eq!(measured.measured_input(&messages, retained), Some(500));
    let before = measured.estimate_growth(&messages, 500, retained);
    let assistant_bytes = portable(messages.last().unwrap()).encode().len();

    messages.push(first_view.clone());
    let after = measured.estimate_growth(&messages, 500, retained);
    assert_eq!(
        after - before,
        measured.estimate_bytes(assistant_bytes + portable(&first_view).encode().len())
            - measured.estimate_bytes(assistant_bytes)
            + 85
    );
    assert_eq!(
        after,
        measured.estimate_growth(&messages, 500 - 85, expiring) + 85
    );
}

#[test]
fn returned_messages_do_not_enter_the_unmeasured_agent_estimate() {
    let directory = Directory::new();
    let mut agent = agent(&directory);
    let image = image();
    agent.messages.lock().unwrap().extend([
        message("user", "Original task"),
        Prompt::new("Failed prompt".into(), vec![image]).message(),
        message("user", "Additional unanswered input"),
        message("user", "Continue without the image"),
    ]);
    let messages = agent.messages.lock().unwrap().clone();
    let original = agent.locked_estimate();
    let event = Value::object([
        ("type", Value::string("turn_returned")),
        ("from_message", Value::number(2)),
        ("after_message", Value::number(4)),
    ]);
    agent.context.restore_returned(&[event], messages.len());
    let mode = agent.modes.current();
    let projected = agent.projected_context(&agent.context, &messages, mode);
    assert_eq!(
        projected,
        vec![
            agent.current_system_message_for(&messages, mode),
            messages[1].clone(),
            messages[4].clone()
        ]
    );
    let expected = (context::bytes_for(&agent.transport_messages(), agent.client.inputs())
        + crate::tools::encoded_size())
    .div_ceil(4);
    assert_eq!(agent.locked_estimate(), expected);
    assert!(expected < original);
}
