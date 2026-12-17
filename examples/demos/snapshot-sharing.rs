//! Exact authorized library snapshot, local IDs, restart and redaction.
use replicant_engine::{
    clock::TestClock,
    continuity::{Principal, Role, Store},
    inference::{Response, Usage, fixture_decision},
    policy::Action,
};
use std::sync::Arc;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
async fn step(s: &Store, action: Action) -> Result<()> {
    let j = s.claim().await?.ok_or("missing opportunity")?;
    let mut decision = fixture_decision("creator");
    decision.action = action;
    s.finish_response(
        &j,
        Response {
            life_id: j.life_id.clone(),
            epoch: j.epoch as u64,
            decision,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
            },
        },
    )
    .await?;
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let clock = TestClock::default();
    let s = Store::with_clock(dir.path(), Arc::new(clock.clone())).await?;
    let owner = Principal {
        actor_id: "creator".into(),
        display_name: "Creator".into(),
        role: Role::Operator,
        life_scope: "*".into(),
    };
    let mut ids = vec![];
    for key in ["a", "b"] {
        ids.push(
            s.create(&owner, key, include_str!("../mara.toml"), "UTC")
                .await?
                .id,
        );
        step(&s, Action::Wait {}).await?;
    }
    let (a, b) = (&ids[0], &ids[1]);
    let offer = s
        .introduce(&owner, a, b, "intro", "You both enjoy reading.")
        .await?;
    s.process_introductions().await?;
    for _ in 0..2 {
        step(
            &s,
            Action::RespondIntroduction {
                invitation_id: offer["offer_id"].as_str().ok_or("offer missing")?.into(),
                accept: true,
            },
        )
        .await?;
    }
    s.process_introductions().await?;
    s.deliver(&owner, b, "opt-in", "Choose freely.").await?;
    step(
        &s,
        Action::ContactProactive {
            participant: a.clone(),
            enabled: true,
        },
    )
    .await?;
    let work = replicant_engine::reading_demo::story();
    s.grant_work(&owner, a, "work", &work).await?;
    step(&s, Action::Wait {}).await?;
    let permission = s
        .permit_sharing(
            &owner,
            a,
            "permission",
            &replicant_engine::continuity::SharePermissionInput {
                recipient: b.clone(),
                work_id: work.work_id.clone(),
                revision: work.revision(),
                purpose: "reading".into(),
                allowed_use: "private_read".into(),
                assessment: "clear_for_export".into(),
            },
        )
        .await?;
    s.deliver(&owner, a, "private-writing", "Choose freely.")
        .await?;
    step(
        &s,
        Action::Create {
            title: "Private notes".into(),
            body: "PRIVATE_DRAFT_CANARY".into(),
            inspirations: vec![],
        },
    )
    .await?;
    // Consume the private writing result before the separate sharing request.
    step(&s, Action::Wait {}).await?;
    s.deliver(&owner, a, "share", "Choose freely.").await?;
    step(
        &s,
        Action::Share {
            recipient: b.clone(),
            work_id: work.work_id.clone(),
            revision: work.revision(),
            purpose: "reading".into(),
            allowed_use: "private_read".into(),
        },
    )
    .await?;
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), Arc::new(clock)).await?;
    s.process_peer_messages().await?;
    s.process_peer_messages().await?;
    let library = s.inspect_library(&owner, b).await?;
    assert_eq!(
        library["items"].as_array().ok_or("missing library")?.len(),
        1
    );
    let local_id = library["items"][0]["work_id"]
        .as_str()
        .ok_or("missing copy")?
        .to_owned();
    let local_revision = library["items"][0]["revision"]
        .as_str()
        .ok_or("missing revision")?
        .to_owned();
    assert_ne!(local_id, work.work_id);
    assert_ne!(local_revision, work.revision());
    step(
        &s,
        Action::Read {
            work_id: local_id.clone(),
            revision: local_revision,
        },
    )
    .await?;
    let job = s.claim().await?.ok_or("missing read result")?;
    let prompt = s.inference_request(&job).await?.prompt;
    let visible: serde_json::Value = serde_json::from_str(&prompt)?;
    assert_eq!(visible["reading"]["read_result"]["text"], work.body);
    assert!(!prompt.contains("PRIVATE_DRAFT_CANARY"));
    let mut decision = fixture_decision("creator");
    decision.action = Action::Wait {};
    s.finish_response(
        &job,
        Response {
            life_id: job.life_id.clone(),
            epoch: job.epoch as u64,
            decision,
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
            },
        },
    )
    .await?;
    s.revoke_sharing(
        &owner,
        a,
        "revoke",
        permission["permission_id"]
            .as_str()
            .ok_or("missing permission")?,
    )
    .await?;
    assert_eq!(
        s.inspect_library(&owner, b).await?["items"]
            .as_array()
            .ok_or("missing library")?
            .len(),
        1
    );
    s.revoke_work(&owner, b, "redact", &local_id).await?;
    s.process_peer_messages().await?;
    assert!(
        s.inspect_library(&owner, b).await?["items"]
            .as_array()
            .ok_or("missing library")?
            .is_empty()
    );
    s.rebuild_graph(&owner, b).await?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"scope":"Scripted exact-text sharing after scoped operator export assessment; no live model or draft export","recipient_snapshots":1,"restarts":1,"recipient_local_ids":true,"exact_text_reached_recipient_model":true,"private_draft_exposed":false,"duplicate_copies":0,"source_revocation_erased_received_copy":false,"local_redaction_removed_recall_access":true,"passed":true})
        )?
    );
    s.close().await;
    Ok(())
}
