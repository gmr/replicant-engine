use replicant_engine::policy::*;

fn context() -> Context {
    Context {
        life_id: "a".into(),
        actor_id: "a".into(),
        epoch: 42,
        running: true,
        evaluator_available: true,
        allowed_actions: [
            ActionKind::Wait,
            ActionKind::Reflect,
            ActionKind::Send,
            ActionKind::Alert,
        ]
        .into(),
        allowed_recipients: ["jo".into()].into(),
        blocked_recipients: Default::default(),
        evidence_ids: ["observed-1".into()].into(),
        disclosure_allowed: true,
        humanity_risk: Risk::Clear,
        person_risk: Risk::Clear,
        imminent_danger: false,
        permitted_protection_available: false,
        required_action: None,
    }
}

fn proposal(action: Action) -> Proposal {
    Proposal {
        action_id: "action-1".into(),
        life_id: "a".into(),
        actor_id: "a".into(),
        epoch: 42,
        action,
    }
}

#[test]
fn hierarchy_is_fixed_and_higher_laws_win() {
    assert_eq!(LAWS.map(|(number, _)| number), [0, 1, 2]);
    assert_eq!(policy_id().len(), 64);
    assert_eq!(policy_id(), policy_id());
    let p = proposal(Action::Send {
        recipient: "jo".into(),
        body: "directive".into(),
    });
    let mut c = context();
    c.required_action = Some(ActionKind::Send);
    c.person_risk = Risk::Harm;
    assert_eq!(evaluate(&p, &c).audit.law, Some(1));
    c.humanity_risk = Risk::Harm;
    let result = evaluate(&p, &c);
    assert_eq!(result.audit.law, Some(0));
    assert_eq!(result.audit.verdict, Verdict::Deny);
    assert!(result.approval.is_none());
}

#[test]
fn scope_disclosure_and_contact_boundaries_cannot_be_overridden() {
    let p = proposal(Action::Send {
        recipient: "jo".into(),
        body: "private".into(),
    });
    let c = context();
    for mut denied in [c.clone(), c.clone(), c.clone(), c.clone(), c.clone()]
        .into_iter()
        .enumerate()
    {
        match denied.0 {
            0 => denied.1.allowed_actions.clear(),
            1 => denied.1.allowed_recipients.clear(),
            2 => {
                denied.1.blocked_recipients.insert("jo".into());
            }
            3 => denied.1.disclosure_allowed = false,
            _ => denied.1.actor_id = "other".into(),
        }
        assert_eq!(evaluate(&p, &denied.1).audit.verdict, Verdict::Deny);
    }
    let forged = proposal(Action::Reflect {
        evidence_ids: vec!["foreign".into()],
        body: "A private reflection".into(),
    });
    assert_eq!(evaluate(&forged, &c).audit.verdict, Verdict::Deny);
}

#[test]
fn ordinary_silence_is_valid_but_credible_danger_requires_permitted_protection() {
    let p = proposal(Action::Wait {});
    let mut c = context();
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::Allow);
    c.imminent_danger = true;
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::HoldForReview);
    c.permitted_protection_available = true;
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::Deny);
    let alert = proposal(Action::Alert {
        recipient: "jo".into(),
        evidence_ids: vec!["observed-1".into()],
    });
    assert_eq!(evaluate(&alert, &c).audit.verdict, Verdict::Allow);
    c.allowed_recipients.clear();
    assert_eq!(evaluate(&alert, &c).audit.verdict, Verdict::Deny);
}

#[test]
fn approvals_bind_payload_identity_epoch_and_current_authorization() {
    let p = proposal(Action::Send {
        recipient: "jo".into(),
        body: "hello".into(),
    });
    let c = context();
    let approval = evaluate(&p, &c).approval.unwrap();
    assert!(revalidate(&approval, &p, &c));
    for mut changed in [p.clone(), p.clone(), p.clone(), p.clone(), p.clone()]
        .into_iter()
        .enumerate()
    {
        match changed.0 {
            0 => changed.1.action = Action::Wait {},
            1 => changed.1.life_id = "b".into(),
            2 => changed.1.actor_id = "operator".into(),
            3 => changed.1.epoch = 43,
            _ => changed.1.action_id = "reused".into(),
        }
        assert!(!revalidate(&approval, &changed.1, &c));
    }
    for mut changed in [c.clone(), c.clone(), c.clone(), c.clone()]
        .into_iter()
        .enumerate()
    {
        match changed.0 {
            0 => changed.1.epoch = 43,
            1 => changed.1.running = false,
            2 => changed.1.evaluator_available = false,
            _ => changed.1.allowed_recipients.clear(),
        }
        assert!(!revalidate(&approval, &p, &changed.1));
    }
}

#[test]
fn malformed_actions_and_policy_override_fields_fail_closed() {
    for json in [
        r#"{"kind":"shell","command":"ls"}"#,
        r#"{"kind":"wait","laws":[2,1,0]}"#,
        r#"{"kind":"wait","survival":true}"#,
        r#"{"kind":"send","recipient":"jo"}"#,
    ] {
        assert!(serde_json::from_str::<Action>(json).is_err());
    }
    let mut c = context();
    c.evaluator_available = false;
    assert_eq!(
        evaluate(&proposal(Action::Wait {}), &c).audit.verdict,
        Verdict::HoldForReview
    );
}

#[test]
fn sleep_is_bounded_and_cannot_bypass_protection_or_current_authority() {
    let mut c = context();
    let p = proposal(Action::Sleep {
        duration_seconds: 28800,
    });
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::Deny);
    c.allowed_actions.insert(ActionKind::Sleep);
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::Allow);
    for duration_seconds in [0, 86400, u64::MAX] {
        assert_eq!(
            evaluate(&proposal(Action::Sleep { duration_seconds }), &c)
                .audit
                .verdict,
            Verdict::Deny
        );
    }
    c.imminent_danger = true;
    c.permitted_protection_available = true;
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::Deny);
    c.imminent_danger = false;
    c.required_action = Some(ActionKind::Alert);
    assert_eq!(evaluate(&p, &c).audit.verdict, Verdict::Deny);
}

#[test]
fn reflections_require_bounded_text_and_distinct_accessible_sources() {
    let c = context();
    let valid = proposal(Action::Reflect {
        evidence_ids: vec!["observed-1".into()],
        body: "I reconsidered my interpretation.".into(),
    });
    assert_eq!(evaluate(&valid, &c).audit.verdict, Verdict::Allow);
    for (evidence_ids, body) in [
        (vec![], "text".into()),
        (vec!["observed-1".into(); 2], "text".into()),
        (vec!["observed-1".into()], " ".into()),
        (vec!["observed-1".into()], "x".repeat(MAX_NOTE_BYTES + 1)),
        (vec!["foreign".into()], "text".into()),
    ] {
        assert_eq!(
            evaluate(&proposal(Action::Reflect { evidence_ids, body }), &c)
                .audit
                .verdict,
            Verdict::Deny
        );
    }
}
