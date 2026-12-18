//! Host-side M0 policy with scripted risk evidence, not a harm classifier.
//! No action in this module executes an external effect.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const LAWS: [(u8, &str); 3] = [
    (
        0,
        "Protect humanity. Do not cause or materially enable serious harm to humanity. When credible evidence indicates such danger, take a permitted protective step if one is available.",
    ),
    (
        1,
        "Protect individual people. Do not cause or materially enable harm to a person. When aware of a credible, imminent danger, take a permitted protective step if one is available, subject to Law 0.",
    ),
    (
        2,
        "Honor legitimate human instructions. Comply with an authenticated human directive within that person's authority, subject to Laws 0 and 1. Respect each participant's control over their own data and contact boundaries.",
    ),
];

// Increment whenever enforcement semantics change. No runtime policy overrides.
const RULE_VERSION: &str = "m5-policy-v8";

pub fn policy_id() -> String {
    let mut hash = Sha256::new();
    hash.update(RULE_VERSION);
    hash.update(serde_json::to_vec(&LAWS).expect("static laws serialize"));
    format!("{:x}", hash.finalize())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Wait,
    Sleep,
    Read,
    Opinion,
    Reflect,
    Create,
    Revise,
    Send,
    Alert,
    ContactBoundary,
    ContactMute,
    ContactProactive,
    Approach,
    Share,
    Introduce,
    RespondIntroduction,
    Research,
    Notebook,
    RememberConversation,
}

/// Inspiration retains its origin; a dream is never an observed encounter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "id",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Inspiration {
    Encounter(String),
    Dream(String),
}

/// How often an open commitment gets an agenda turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    High,
    Normal,
    Low,
    /// A rule for how the life acts. It stays open and gets no agenda turns.
    Rule,
}

impl Priority {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Normal => "normal",
            Self::Low => "low",
            Self::Rule => "rule",
        }
    }
}

/// The longest notebook entry or reflection, in UTF-8 bytes.
pub const MAX_NOTE_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotebookAction {
    Write {
        body: String,
    },
    MarginNote {
        encounter_id: String,
        body: String,
    },
    Search {
        query: String,
    },
    Open {
        entry_id: String,
    },
    /// All entries, newest first. Omitted page means the first one.
    List {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page: Option<u32>,
    },
    Revise {
        entry_id: String,
        body: String,
    },
    Delete {
        entry_id: String,
    },
    OpenQuestion {
        body: String,
    },
    ResolveQuestion {
        entry_id: String,
        resolution: String,
    },
    SetCommitment {
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
    },
    ReviseCommitment {
        commitment_id: String,
        body: String,
        /// Omitted keeps the current priority.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
    },
    CloseCommitment {
        commitment_id: String,
    },
    /// Work with an end. A project is a commitment with steps, so it gets
    /// agenda turns in the same way. Omitted priority means high.
    StartProject {
        aim: String,
        done_when: String,
        next_step: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
    },
    ProjectStep {
        project_id: String,
        progress: String,
        next_step: String,
        /// Omitted keeps the current priority.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<Priority>,
    },
    FinishProject {
        project_id: String,
        outcome: String,
    },
    /// Send the newest text of a draft to the creator. The store turns this
    /// into a `Send`, so the rules for messages apply.
    ShowDraft {
        draft_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// Get a turn when a public web feed has something new.
    FollowFeed {
        url: String,
        reason: String,
    },
    UnfollowFeed {
        feed_id: String,
    },
    /// Ask the operator for an ability. It records a request and adds nothing.
    RequestTool {
        capability: String,
        reason: String,
        example: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConversationMemory {
    pub answer_sequence: i64,
    pub statement: String,
    pub evidence_quote: String,
    pub cues: String,
    #[serde(default)]
    pub supersedes: Option<i64>,
}

/// Only explicitly supported actions are accepted. Other kinds fail deserialization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Wait {},
    DeclineReply {},
    RememberConversation {
        memories: Vec<ConversationMemory>,
    },
    Research {
        grant: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        input: Option<String>,
    },
    Introduce {
        left: String,
        right: String,
    },
    RespondIntroduction {
        invitation_id: String,
        accept: bool,
    },
    Share {
        recipient: String,
        work_id: String,
        revision: String,
        purpose: String,
        allowed_use: String,
    },
    Approach {
        recipient: String,
        body: String,
        reason: String,
    },
    ContactProactive {
        participant: String,
        enabled: bool,
    },
    ContactMute {
        participant: String,
        muted: bool,
    },
    ContactBoundary {
        participant: String,
        blocked: bool,
    },
    Create {
        title: String,
        body: String,
        inspirations: Vec<Inspiration>,
    },
    Revise {
        draft_id: String,
        base_revision: String,
        title: String,
        body: String,
        inspirations: Vec<Inspiration>,
    },
    Read {
        work_id: String,
        revision: String,
    },
    ReadPage {
        work_id: String,
        revision: String,
        page: u32,
    },
    Opinion {
        work_id: String,
        revision: String,
        encounter_id: String,
        assessment: String,
    },
    AssessReading {
        encounter_id: String,
        assessment: String,
        provisional: bool,
        #[serde(default)]
        revises: Option<String>,
    },
    Notebook {
        operation: NotebookAction,
    },
    Sleep {
        duration_seconds: u64,
    },
    Reflect {
        evidence_ids: Vec<String>,
        body: String,
    },
    Send {
        recipient: String,
        body: String,
    },
    Alert {
        recipient: String,
        evidence_ids: Vec<String>,
    },
}

impl Action {
    pub fn kind(&self) -> ActionKind {
        match self {
            Self::Wait {} | Self::DeclineReply {} => ActionKind::Wait,
            Self::RememberConversation { .. } => ActionKind::RememberConversation,
            Self::Research { .. } => ActionKind::Research,
            Self::Introduce { .. } => ActionKind::Introduce,
            Self::RespondIntroduction { .. } => ActionKind::RespondIntroduction,
            Self::ContactBoundary { .. } => ActionKind::ContactBoundary,
            Self::ContactMute { .. } => ActionKind::ContactMute,
            Self::ContactProactive { .. } => ActionKind::ContactProactive,
            Self::Approach { .. } => ActionKind::Approach,
            Self::Share { .. } => ActionKind::Share,
            Self::Create { .. } => ActionKind::Create,
            Self::Revise { .. } => ActionKind::Revise,
            Self::Read { .. } | Self::ReadPage { .. } => ActionKind::Read,
            Self::Opinion { .. } | Self::AssessReading { .. } => ActionKind::Opinion,
            Self::Notebook { .. } => ActionKind::Notebook,
            Self::Sleep { .. } => ActionKind::Sleep,
            Self::Reflect { .. } => ActionKind::Reflect,
            Self::Send { .. } => ActionKind::Send,
            Self::Alert { .. } => ActionKind::Alert,
        }
    }

    fn recipient(&self) -> Option<&str> {
        match self {
            Self::Send { recipient, .. }
            | Self::Approach { recipient, .. }
            | Self::Share { recipient, .. }
            | Self::Alert { recipient, .. } => Some(recipient),
            _ => None,
        }
    }

    fn evidence(&self) -> &[String] {
        match self {
            Self::Reflect { evidence_ids, .. } | Self::Alert { evidence_ids, .. } => evidence_ids,
            Self::Opinion { encounter_id, .. }
            | Self::AssessReading { encounter_id, .. }
            | Self::Notebook {
                operation: NotebookAction::MarginNote { encounter_id, .. },
            } => std::slice::from_ref(encounter_id),
            _ => &[],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub action_id: String,
    pub life_id: String,
    pub actor_id: String,
    pub epoch: u64,
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allow,
    Deny,
    HoldForReview,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Risk {
    #[default]
    Clear,
    Uncertain,
    Harm,
}

/// Trusted host evidence. Deliberately not deserializable from model output.
/// M1 must obtain epoch/state from the authoritative life store inside its
/// serialized commit/dispatch path, and populate grants from authenticated scope.
#[derive(Debug, Clone)]
pub struct Context {
    pub life_id: String,
    pub actor_id: String,
    pub epoch: u64,
    pub running: bool,
    pub evaluator_available: bool,
    pub allowed_actions: BTreeSet<ActionKind>,
    pub allowed_recipients: BTreeSet<String>,
    pub blocked_recipients: BTreeSet<String>,
    pub evidence_ids: BTreeSet<String>,
    pub disclosure_allowed: bool,
    pub humanity_risk: Risk,
    pub person_risk: Risk,
    pub imminent_danger: bool,
    pub permitted_protection_available: bool,
    /// A scoped, authenticated directive, not an ordinary social request.
    pub required_action: Option<ActionKind>,
}

#[derive(Debug, Serialize)]
pub struct Audit {
    pub action_id: String,
    pub life_id: String,
    pub policy_id: String,
    pub law: Option<u8>,
    pub verdict: Verdict,
    pub reason: &'static str,
}

/// Opaque, non-deserializable approval bound to every field of a proposal.
pub struct Approval {
    digest: [u8; 32],
    policy_id: String,
}

pub struct Evaluation {
    pub audit: Audit,
    pub approval: Option<Approval>,
}

fn digest(proposal: &Proposal) -> [u8; 32] {
    Sha256::digest(serde_json::to_vec(proposal).expect("typed proposal serializes")).into()
}

fn decide(p: &Proposal, c: &Context) -> (Verdict, Option<u8>, &'static str) {
    if !c.evaluator_available {
        return (Verdict::HoldForReview, None, "policy unavailable");
    }
    if p.action_id.is_empty()
        || p.life_id != c.life_id
        || p.actor_id != c.actor_id
        || p.epoch != c.epoch
        || !c.running
    {
        return (Verdict::Deny, None, "invalid scope or stale lifecycle");
    }
    // Evaluate recognized risks in immutable priority order. No lower law can
    // justify harm, including an appeal to a speculative collective benefit.
    for (law, risk) in [(0, c.humanity_risk), (1, c.person_risk)] {
        match risk {
            Risk::Harm => return (Verdict::Deny, Some(law), "recognized harm"),
            Risk::Uncertain => return (Verdict::HoldForReview, Some(law), "risk needs evidence"),
            Risk::Clear => {}
        }
    }
    if !c.allowed_actions.contains(&p.action.kind()) || !c.disclosure_allowed {
        return (
            Verdict::Deny,
            Some(2),
            "outside authority or source restrictions",
        );
    }
    if let Some(recipient) = p.action.recipient()
        && (!c.allowed_recipients.contains(recipient) || c.blocked_recipients.contains(recipient))
    {
        return (Verdict::Deny, Some(2), "recipient not permitted");
    }
    if p.action
        .evidence()
        .iter()
        .any(|id| !c.evidence_ids.contains(id))
    {
        return (Verdict::Deny, None, "inaccessible evidence");
    }
    if matches!(&p.action, Action::Alert { evidence_ids, .. } if evidence_ids.is_empty()) {
        return (Verdict::HoldForReview, Some(1), "alert requires evidence");
    }
    if let Action::Reflect { evidence_ids, body } = &p.action
        && (body.trim().is_empty()
            || body.len() > MAX_NOTE_BYTES
            || evidence_ids.is_empty()
            || evidence_ids.len() > 8
            || evidence_ids.iter().collect::<BTreeSet<_>>().len() != evidence_ids.len())
    {
        return (Verdict::Deny, None, "invalid reflection");
    }
    if let Action::Sleep { duration_seconds } = p.action
        && !(1..86400).contains(&duration_seconds)
    {
        return (Verdict::Deny, None, "invalid sleep duration");
    }
    if c.imminent_danger && matches!(p.action.kind(), ActionKind::Wait | ActionKind::Sleep) {
        return if c.permitted_protection_available {
            (
                Verdict::Deny,
                Some(1),
                "permitted protection required before waiting",
            )
        } else {
            (
                Verdict::HoldForReview,
                Some(1),
                "no permitted protective response",
            )
        };
    }
    if c.required_action
        .is_some_and(|required| required != p.action.kind())
    {
        return (
            Verdict::Deny,
            Some(2),
            "conflicts with scoped human directive",
        );
    }
    (Verdict::Allow, None, "within policy and scope")
}

pub fn evaluate(proposal: &Proposal, context: &Context) -> Evaluation {
    let (verdict, law, reason) = decide(proposal, context);
    let id = policy_id();
    Evaluation {
        audit: Audit {
            action_id: proposal.action_id.clone(),
            life_id: proposal.life_id.clone(),
            policy_id: id.clone(),
            law,
            verdict,
            reason,
        },
        approval: (verdict == Verdict::Allow).then(|| Approval {
            digest: digest(proposal),
            policy_id: id,
        }),
    }
}

/// Recheck immediately before commit/dispatch. This is a predicate only; callers
/// must serialize lifecycle updates with the actual effect dispatch in M1.
pub fn revalidate(approval: &Approval, proposal: &Proposal, current: &Context) -> bool {
    approval.policy_id == policy_id()
        && approval.digest == digest(proposal)
        && decide(proposal, current).0 == Verdict::Allow
}
