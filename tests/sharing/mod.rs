use super::peers::{act, finish, opt, owner, response, setup};
use replicant_engine::{
    continuity::{Error, SharePermissionInput, Store, WorkInput},
    policy::Action,
};
use serde_json::Value;
fn work() -> WorkInput {
    WorkInput {
        work_id: "private-source-id".into(),
        title: "A public story".into(),
        creator: "Example Author".into(),
        provenance: "PRIVATE_PROVENANCE_CANARY".into(),
        body: "At dawn, the reader opened a book and found an invitation to wonder.".into(),
    }
}
fn permission(peer: &str, w: &WorkInput) -> SharePermissionInput {
    SharePermissionInput {
        recipient: peer.into(),
        work_id: w.work_id.clone(),
        revision: w.revision(),
        purpose: "reading".into(),
        allowed_use: "private_read".into(),
        assessment: "clear_for_export".into(),
    }
}
fn share(peer: &str, w: &WorkInput) -> Action {
    Action::Share {
        recipient: peer.into(),
        work_id: w.work_id.clone(),
        revision: w.revision(),
        purpose: "reading".into(),
        allowed_use: "private_read".into(),
    }
}
async fn grant(s: &Store, a: &str, b: &str) -> String {
    s.grant_work(&owner(), a, "work", &work()).await.unwrap();
    finish(s, Action::Wait {}).await;
    s.permit_sharing(&owner(), a, "permission", &permission(b, &work()))
        .await
        .unwrap()["permission_id"]
        .as_str()
        .unwrap()
        .into()
}
async fn library(s: &Store, id: &str) -> Value {
    s.inspect_library(&owner(), id).await.unwrap()
}
#[tokio::test]
async fn exact_snapshot_has_recipient_ids_and_no_sender_history_or_onward_permission() {
    let (_dir, _clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    s.grant_work(&owner(), &a, "work", &work()).await.unwrap();
    let read = finish(
        &s,
        Action::Read {
            work_id: work().work_id,
            revision: work().revision(),
        },
    )
    .await;
    finish(
        &s,
        Action::Opinion {
            work_id: work().work_id,
            revision: work().revision(),
            encounter_id: read.receipt_id.clone(),
            assessment: "PRIVATE_OPINION_CANARY".into(),
        },
    )
    .await;
    let grant = s
        .permit_sharing(&owner(), &a, "permission", &permission(&b, &work()))
        .await
        .unwrap();
    act(&s, &a, share(&b, &work())).await;
    s.process_peer_messages().await.unwrap();
    s.process_peer_messages().await.unwrap();
    let catalog = library(&s, &b).await;
    let copy = &catalog["items"][0];
    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);
    let local_id = copy["work_id"].as_str().unwrap().to_owned();
    let local_rev = copy["revision"].as_str().unwrap().to_owned();
    assert_ne!(local_id, work().work_id);
    assert_ne!(local_rev, work().revision());
    finish(
        &s,
        Action::Read {
            work_id: local_id.clone(),
            revision: local_rev.clone(),
        },
    )
    .await;
    let j = s.claim().await.unwrap().unwrap();
    assert_eq!(j.life_id, b);
    let prompt = s.inference_request(&j).await.unwrap().prompt;
    let value: Value = serde_json::from_str(&prompt).unwrap();
    assert_eq!(value["reading"]["read_result"]["text"], work().body);
    for secret in [
        "PRIVATE_PROVENANCE_CANARY",
        "PRIVATE_OPINION_CANARY",
        &read.receipt_id,
        &work().work_id,
        &work().revision(),
    ] {
        assert!(!prompt.contains(secret));
        assert!(!catalog.to_string().contains(secret));
    }
    assert_eq!(value["shared_artifacts"][0]["onward_sharing"], false);
    s.finish_response(&j, response(&j, Action::Wait {}))
        .await
        .unwrap();
    let copied = WorkInput {
        work_id: local_id.clone(),
        ..work()
    };
    let mut forbidden = permission(&a, &copied);
    forbidden.revision = local_rev;
    assert!(matches!(
        s.permit_sharing(&owner(), &b, "onward", &forbidden).await,
        Err(Error::Denied)
    ));
    s.revoke_sharing(
        &owner(),
        &a,
        "revoke",
        grant["permission_id"].as_str().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(library(&s, &b).await["items"].as_array().unwrap().len(), 1); // Ending future access does not erase received knowledge.
    s.revoke_work(&owner(), &b, "redact", &local_id)
        .await
        .unwrap();
    assert!(
        library(&s, &b).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        s.events(&owner(), &a, 0)
            .await
            .unwrap()
            .iter()
            .filter(|e| e.kind == "share_delivered")
            .count(),
        1
    );
    s.rebuild_graph(&owner(), &b).await.unwrap();
    s.close().await;
}
#[tokio::test]
async fn read_access_wrong_revision_and_model_permission_claims_never_authorize_sharing() {
    let (_dir, _clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    s.grant_work(&owner(), &a, "work", &work()).await.unwrap();
    finish(&s, Action::Wait {}).await;
    act(&s, &a, share(&b, &work())).await;
    s.process_peer_messages().await.unwrap();
    assert!(
        library(&s, &b).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let mut input = permission(&b, &work());
    input.assessment = "model_says_safe".into();
    assert!(matches!(
        s.permit_sharing(&owner(), &a, "bad", &input).await,
        Err(Error::Invalid)
    ));
    s.permit_sharing(&owner(), &a, "permit", &permission(&b, &work()))
        .await
        .unwrap();
    let mut wrong = work();
    wrong.body = "Another revision".into();
    act(&s, &a, share(&b, &wrong)).await;
    act(&s, &a, share(&uuid::Uuid::new_v4().to_string(), &work())).await;
    s.process_peer_messages().await.unwrap();
    assert!(
        library(&s, &b).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    s.close().await;
}
#[tokio::test]
async fn source_or_export_revocation_cancels_queued_snapshot_and_regrant_does_not_revive_it() {
    for revoke_source in [true, false] {
        let (_dir, _clock, s, a, b) = setup().await;
        opt(&s, &b, &a, true).await;
        let id = grant(&s, &a, &b).await;
        act(&s, &a, share(&b, &work())).await;
        if revoke_source {
            s.revoke_work(&owner(), &a, "revoke-work", &work().work_id)
                .await
                .unwrap();
            s.grant_work(&owner(), &a, "regrant", &work())
                .await
                .unwrap();
        } else {
            s.revoke_sharing(&owner(), &a, "revoke-share", &id)
                .await
                .unwrap();
        }
        s.permit_sharing(&owner(), &a, "new-permission", &permission(&b, &work()))
            .await
            .unwrap();
        s.process_peer_messages().await.unwrap();
        assert!(
            library(&s, &b).await["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        s.close().await;
    }
}
#[tokio::test]
async fn partial_commit_preserves_one_snapshot_and_reconciles_without_restoring_revoked_copy() {
    let (dir, clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    grant(&s, &a, &b).await;
    act(&s, &a, share(&b, &work())).await;
    let pool = sqlx::SqlitePool::connect(&format!(
        "sqlite://{}",
        dir.path()
            .join("lives")
            .join(&a)
            .join("life.sqlite")
            .display()
    ))
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE commit_fault(id TEXT REFERENCES identity(life_id) DEFERRABLE INITIALLY DEFERRED); CREATE TRIGGER fail_ack AFTER UPDATE OF status ON contact_outbox WHEN NEW.status='delivered' BEGIN INSERT INTO commit_fault VALUES ('missing'); END;").execute(&pool).await.unwrap();
    assert!(s.process_peer_messages().await.is_err());
    let copy = library(&s, &b).await["items"][0]["work_id"]
        .as_str()
        .unwrap()
        .to_owned();
    s.revoke_work(&owner(), &b, "local-redaction", &copy)
        .await
        .unwrap();
    sqlx::raw_sql("DROP TRIGGER fail_ack; DROP TABLE commit_fault;")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    s.close().await;
    drop(s);
    let s = Store::with_clock(dir.path(), std::sync::Arc::new(clock))
        .await
        .unwrap();
    s.process_peer_messages().await.unwrap();
    s.process_peer_messages().await.unwrap();
    assert!(
        library(&s, &b).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    for (id, kind) in [(&a, "share_delivered"), (&b, "share_received")] {
        assert_eq!(
            s.events(&owner(), id, 0)
                .await
                .unwrap()
                .iter()
                .filter(|e| e.kind == kind)
                .count(),
            1
        );
    }
    s.close().await;
}

#[tokio::test]
async fn altered_snapshot_or_obsolete_policy_assessment_is_cancelled_before_delivery() {
    for mutation in [
        "UPDATE share_outbox SET snapshot=json_set(snapshot,'$.body','PRIVATE_CANARY')",
        "UPDATE share_permissions SET policy_id='obsolete-policy'",
    ] {
        let (dir, _clock, s, a, b) = setup().await;
        opt(&s, &b, &a, true).await;
        grant(&s, &a, &b).await;
        act(&s, &a, share(&b, &work())).await;
        let pool = sqlx::SqlitePool::connect(&format!(
            "sqlite://{}",
            dir.path()
                .join("lives")
                .join(&a)
                .join("life.sqlite")
                .display()
        ))
        .await
        .unwrap();
        sqlx::query(mutation).execute(&pool).await.unwrap();
        pool.close().await;
        s.process_peer_messages().await.unwrap();
        assert!(
            library(&s, &b).await["items"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(
            !s.events(&owner(), &b, 0)
                .await
                .unwrap()
                .iter()
                .any(|e| e.kind == "share_received")
        );
        s.close().await;
    }
}
#[tokio::test]
async fn restoring_export_permissions_and_a_pending_snapshot_never_renews_authority() {
    use replicant_engine::{
        clock::TestClock,
        continuity::{create_backup_key, restore_backup},
    };
    let (dir, _clock, s, a, b) = setup().await;
    opt(&s, &b, &a, true).await;
    grant(&s, &a, &b).await;
    act(&s, &a, share(&b, &work())).await;
    s.transition(&owner(), &a, "pause", "paused").await.unwrap();
    let key = dir.path().join("backup.key");
    create_backup_key(&key).unwrap();
    let archive = dir.path().join("archive");
    s.backup_life(&owner(), &a, &archive, &key).await.unwrap();
    let restored = dir.path().join("restored");
    restore_backup(&archive, &key, &dir.path().join("reasoning.key"), &restored)
        .await
        .unwrap();
    let r = Store::with_clock(&restored, std::sync::Arc::new(TestClock::default()))
        .await
        .unwrap();
    assert!(
        r.inspect_share_permissions(&owner(), &a).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    r.process_peer_messages().await.unwrap();
    assert_eq!(
        r.inspect_status(&owner(), &a).await.unwrap()["contact_waiting"]["outgoing_pending"],
        0
    );
    assert!(
        !r.events(&owner(), &a, 0)
            .await
            .unwrap()
            .iter()
            .any(|e| e.kind == "share_delivered")
    );
    assert!(
        library(&s, &b).await["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    r.close().await;
    s.close().await;
}
