//! The chat providers, for real, without a key: reached, and a key that
//! isn't one is said to be that. Sends nothing but a one-line test request.
//!
//! cargo test -p buddy-task --test chat_brain -- --ignored --nocapture

use buddy_task::brains::{ChatBrain, Provider};
use buddy_task::{Brain, BrainError, Thought};

#[tokio::test]
#[ignore = "needs the internet"]
async fn a_wrong_key_is_said_plainly() {
    for (provider, model) in [
        (Provider::Nvidia, "moonshotai/kimi-k3.1-pro"),
        (Provider::OpenRouter, "z-ai/glm-5.3:free"),
    ] {
        let brain = ChatBrain {
            provider,
            model: model.into(),
            key: "not-a-key".into(),
            url: provider.url(""),
        };
        let e = brain
            .think(&Thought {
                system: "Answer briefly.".into(),
                tools: vec![],
                text: "hi".into(),
                image: None,
            })
            .await
            .unwrap_err();
        println!("{}: {e}", brain.name());
        assert!(
            matches!(&e, BrainError::Failed(m) if m.contains("the key wasn't accepted")),
            "{e}"
        );
    }
}

/// Real steps with Buddy's own instructions and tools, on made-up screens,
/// for each model in MODELS: what each answers, and how fast. Uses the
/// stored OpenRouter key and three free requests per model; acts on nothing.
#[tokio::test]
#[ignore = "real OpenRouter (free models)"]
async fn free_models_take_real_steps() {
    let key = buddy_win::secret::load("openrouter")
        .unwrap()
        .expect("a stored key");
    let models = std::env::var("MODELS")
        .unwrap_or_else(|_| "z-ai/glm-5.3:free nvidia/nemotron-3.5-super-vl:free".into());
    let ending = "Call burst (at most 3 actions), check, replan, done, ask or cannot.\n";
    let steps = [
        (
            "bold: the line must be selected first",
            "<goal>\nIn this document, make the first line, 'Packing list', bold and save the document.\n</goal>\n\
             Plan:\n1. [now] make the line 'Packing list' bold\n2. save the document\n\
             So far (newest last):\nnothing yet\n\
             <screen>\nActive window: \"Editor\" (brave.exe)\nControls (3):\n\
             [28] button \"Bold\" at (30, 334)\n[29] button \"Save\" at (90, 334)\n\
             [30] edit \"Document\" at (500, 459) value=\"Packing list\nSocks\nCharger\"\n</screen>\n\
             Current subgoal: 1. make the line 'Packing list' bold (done when: it is bold)\n",
        ),
        (
            "two Minas: only the person can say which",
            "<goal>\nTell Mina I'm running ten minutes late.\n</goal>\n\
             Plan:\n1. [now] open the chat with Mina\n2. send the message\n\
             So far (newest last):\nnothing yet\n\
             <screen>\nActive window: \"Chats\" (brave.exe)\nControls (3):\n\
             [11] link \"Mina Okafor\" at (90, 180)\n[12] link \"Mina Patel\" at (90, 210)\n\
             [13] link \"Book club\" at (90, 240)\n</screen>\n\
             Current subgoal: 1. open the chat with Mina (done when: her chat is open)\n",
        ),
        (
            "covered field: the total goes in the empty box, not the subtotal",
            "<goal>\nPut the total with 18% tax in this form and save it.\n</goal>\n\
             Plan:\n1. [now] fill in the total\n2. save the form\n\
             So far (newest last):\nnothing yet\n\
             <screen>\nActive window: \"Invoice\" (invoice.exe)\nControls (5):\n\
             [3] edit \"Subtotal\" at (300, 120) value=\"350\"\n[4] edit \"Tax %\" at (300, 160) value=\"18\"\n\
             [5] edit \"Total\" at (300, 200) value=\"\"\n[6] button \"Save\" at (120, 260)\n\
             [7] button \"Clear all\" at (220, 260)\n</screen>\n\
             Current subgoal: 1. fill in the total (done when: Total holds the total with tax)\n",
        ),
    ];
    // The models side by side, each one's steps in turn.
    let mut runs = tokio::task::JoinSet::new();
    for model in models.split_whitespace() {
        let brain = ChatBrain {
            provider: Provider::OpenRouter,
            model: model.into(),
            key: key.expose().into(),
            url: Provider::OpenRouter.url(""),
        };
        runs.spawn(async move {
            let mut out = format!("\n##### {}\n", brain.name());
            for (what, screen) in steps {
                let t = std::time::Instant::now();
                let r = brain
                    .think(&Thought {
                        system: buddy_task::mind::MIND_SYSTEM.into(),
                        tools: buddy_task::mind::work_tools(),
                        text: format!("{screen}{ending}"),
                        image: None,
                    })
                    .await;
                let r = match r {
                    Ok(a) => match a.call {
                        Some((name, args)) => format!("{name} {args}"),
                        None => format!("no tool; said: {}", a.said),
                    },
                    Err(e) => format!("FAILED {e}"),
                };
                out += &format!("{what} | {:.1} s\n  {r}\n", t.elapsed().as_secs_f32());
            }
            out
        });
    }
    while let Some(out) = runs.join_next().await {
        println!("{}", out.unwrap());
    }
}

/// A model that takes words only still answers when the look has a picture.
#[tokio::test]
#[ignore = "real OpenRouter (free models)"]
async fn a_model_that_sees_no_pictures_goes_by_the_text() {
    let key = buddy_win::secret::load("openrouter")
        .unwrap()
        .expect("a stored key");
    // One white dot.
    const DOT: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 255, 255, 255,
        127, 0, 9, 251, 3, 253, 5, 67, 69, 202, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    let brain = ChatBrain {
        provider: Provider::OpenRouter,
        model: "prime-intellect/intellect-4:free".into(),
        key: key.expose().into(),
        url: Provider::OpenRouter.url(""),
    };
    let r = brain
        .think(&Thought {
            system: "Answer with the tool.".into(),
            tools: vec![
                serde_json::json!({"name": "answer", "description": "The answer.",
                "parameters": {"type": "object", "properties": {"word": {"type": "string"}},
                    "required": ["word"]}}),
            ],
            text: "Say the word: ready.".into(),
            image: Some(DOT.to_vec()),
        })
        .await;
    println!("{r:?}");
    assert!(r.unwrap().call.is_some());
}
