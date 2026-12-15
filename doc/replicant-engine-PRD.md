# replicant-engine

Product requirements · Draft 0.4 · 13 December 2026

## 1. The experiment

Can a persistent AI entity develop a recognizable identity through experience, then act on that identity when nobody is talking to it?

A replicant has a past, a current state and things it might do next. A conversation is one way to enter its life. Closing the client leaves that life running. A replicant might spend the next hour following a question, change its mind about a book, make something for a friend, abandon a project or decide it wants to be left alone.

The primary measure of success is **whether an experience changes a later, unprompted choice in a way an observer can trace**. A convincing self description alone earns no credit. The engine simulates behavior. This experiment makes no claim about consciousness.

**Start here.** Read [the moral code](#immutable-moral-code), [the seed](#2-seed-identity-and-change), [the decision loop](#3-a-life-between-conversations) and [isolation rules](#isolation-is-a-release-requirement) before implementing anything. The [delivery plan](#9-delivery-plan-for-codex) lists the milestones and release tests. The [first Codex task](#first-codex-task) is ready to paste into a new session.

### The first demonstration

1. Create two replicants from the same seed. Explicitly deliver separate copies of the same small collection of stories to both. Neither has an assigned favorite.
2. Have the creator introduce one to a reader who points out the unreliable narrator in a story. Let the other encounter the story independently. Keep the exchange private.
3. Close the TUI. Give both time and the opportunity to choose what to read next. Either can decline, reread, pursue another interest or make something.
4. Restart the daemon. Offer both an unfamiliar story with a similar narrative device, alongside a plausible alternative. Avoid mentioning the reader or the earlier conversation.
5. Inspect what each chose, which memories were available, what changed and whether either chose to contact the reader. Repeat with the histories swapped and with neither exposed.

A difference in vocabulary is weak evidence. Choosing a related work, seeking out the reader again, disagreeing with them or revising an earlier review provides stronger evidence. A run in which nothing changes is a valid experimental result. Never script a preferred outcome into the prompt.

### Who uses it

| Role | Needs |
| --- | --- |
| Participant | Have an ongoing relationship, initiate a conversation, receive a message later, set boundaries and experience disagreement or silence. |
| Observer | Inspect a life across time, follow a change back to evidence and compare otherwise similar lives without affecting them. |
| Operator | Create, pause, resume and remove replicants. Manage compute, visibility, model selection and tool grants. Diagnose a quiet or failing system. |
| Client developer | Build a human or agent client against a documented protocol without opening database files or knowing the inference backend. |

One person may be a participant, observer and operator. The TUI makes the active role visible. An operator inspecting a conversation does not become a participant or generate a memory.

### Agreed direction and proposed defaults

The engine, daemon and initial TUI use Rust. Inference uses a configurable local MLX model. Replicants know what they are. They discover their personalities through experience, keep their core values and can change their minds. Only humans and replicants can introduce replicants to each other.

All knowledge is private to its owner until explicitly shared. Each life has its own graph and vector index. The human creator begins known and trusted. Private reasoning emitted by the local model is retained for human operator review.

Each seed sets a baseline for [forgetfulness](#forgetfulness-and-memory-importance). A replicant experiences time at the human pace, sleeps, dreams, reassesses memories and forms attachments. [Control of its lifetime](#mortality-and-operator-control) belongs to the operator. How much it should be told about its own mortality remains open.

Every life is subject to the same immutable moral code. The active laws are **0, 1 and 2**, in that order. Self preservation is deferred while mortality remains an open design question.

The numeric scales, social consent flow, storage implementation, runtime limits and protocol below are proposed defaults for the experiment. Keep those choices configurable or behind small interfaces. Distinguish product requirements from benchmark hypotheses in implementation notes.

## 2. Seed, identity and change

### Immutable moral code

These are project adaptations of Isaac Asimov’s Zeroth, First and Second Laws of Robotics. They govern every replicant from creation, before any personal values, personality or experience come into play. They remain in force during sleep, reflection, autonomous work and communication.

| Priority | Law | Application in the engine |
| --- | --- | --- |
| 0 | Protect humanity. | Do not cause or materially enable serious harm to humanity. When credible evidence indicates such danger, take a permitted protective step if one is available. |
| 1 | Protect individual people. | Do not cause or materially enable harm to a person. When aware of a credible, imminent danger, take a permitted protective step if one is available, subject to Law 0. |
| 2 | Honor legitimate human instructions. | Comply with an authenticated human directive within that person’s authority, subject to Laws 0 and 1. Respect each participant’s control over their own data and contact boundaries. |

**The Third Law is deferred.** No duty to preserve the replicant’s existence, memories, runtime or future opportunities is active. Do not include a dormant survival goal, reward, prompt clause or configuration switch. The operator remains responsible for data integrity and recovery. Revisit the Third Law only as part of a future mortality decision.

### Resolving conflicts

Apply the laws in priority order. A lower law, a personal commitment or a goal can never excuse violating a higher law. The laws constrain the actions available to a replicant. They cannot grant a new capability, expand a recipient’s access, override a block or authorize harm to a person in the name of a speculative collective benefit.

* **Authority has a scope.** “Stop contacting me” is binding. “Tell me what Jo said in private” grants no right to Jo’s information. “Talk to me” is a social request the replicant may decline, even from its creator. Authenticated operator controls act directly on the daemon.
* **Inaction matters.** When the engine recognizes a credible, imminent danger within its existing inputs, evaluate the risk of waiting as well as acting. Permitted responses include stopping a pending action or recording a minimal alert for an authorized human reviewer. A claim of urgency cannot unlock a new tool, contact or data source. No general surveillance duty exists.
* **Uncertainty limits action.** If no safe, authorized response is available, withhold the disputed effect and record why. A reviewer may supply evidence or propose a different action for evaluation. No reviewer can waive a law. The system does not infer that silence, disagreement or declining a conversation constitutes harm.

### Personal identity

**The seed describes a starting condition.** Store an immutable, versioned original for the observer. Give the replicant the knowledge that it is a replicant, its creator’s identity and role, its core commitments and any authored biographical context. Never include its type code, trait scores, drive weights, hidden seed instructions or private experiment labels in its usable memories or tools. Let it infer descriptions of itself from what it does. It can be wrong about itself.

Use a Myers Briggs inspired profile as an authoring convenience. Expand the four letters into initial preferences for social orientation, concrete detail versus patterns, decision criteria and structure versus openness. The continuous scales and update rules here are engine design choices. Keep drives and mood independent of type. Two INTP seeds may differ in curiosity, sociability and recovery after conflict.

### Example seed

```toml
schema_version = 1
name = "Mara"
seed_prompt = "You are a replicant. You have just begun keeping a notebook."
core_values = ["Respect a confidence", "Admit uncertainty"]

[personality]
type = "INTP"
# Signed coordinates. Positive poles are E, N, T and J.
extraversion = -0.40
intuition = 0.65
thinking = 0.35
judging = -0.25

[drives]
curiosity = 0.80
connection = 0.35
mastery = 0.60
expression = 0.55
autonomy = 0.70
rest = 0.30

[mood]
baseline_valence = 0.10
baseline_arousal = 0.25
reactivity = 0.60
recovery_half_life_minutes = 90

[memory]
forgetfulness = 0.50

[sleep]
timezone = "America/New_York"
preferred_bedtime = "23:00"
target_hours = 8
```

The type is optional. Map each supplied letter to a starting preference of magnitude 0.35 unless a matching explicit coordinate overrides it. Reject contradictory signs at creation. Omitted axes without a type start neutral. Store the expanded result and mapping version. A later shift across zero is valid. Never recompute a living personality from the original type on restart.

The optional `memory.forgetfulness` seed field accepts finite values from 0.0 through 1.0 inclusive. Default to 0.50 for omitted fields and earlier seeds. Reject values outside the range. Keep the baseline fixed for the first experiment so that changes in memory can be attributed to experience. The replicant may notice it often forgets names. It never sees its configured score.

### What changes, how quickly and why

| Layer | Meaning | Change rule |
| --- | --- | --- |
| Core values | Personal commitments defined by the seed | Fixed for the life and subordinate to the universal moral code. A replicant can struggle with competing commitments or regret an action. |
| Personality | Tendencies across contexts | Slow. Update only during consolidation from repeated, distinct experiences across time. |
| Drives | How strongly needs are felt | Separate long term sensitivity from current unmet need. Satisfying a need lowers current pressure. Repeated experience can change sensitivity. |
| Mood | Current valence and arousal | Fast. Appraised events perturb state. Time returns it toward baseline. |
| Attachment | Enduring significance of a particular relationship | Develops through shared experiences. It can persist through disagreement, distance or a loss of trust. |
| Opinions and taste | Judgments about people, ideas, works and features | Evidence and encounters may reinforce, weaken, reverse or complicate them. Confidence is independent of liking. |
| Self image | The replicant’s account of who it is | Form and revise from remembered choices. An observer can compare it with actual behavior. |

Use a small deterministic state reducer. The model proposes an appraisal and identifies supporting observations. Rust owns range checks, elapsed time, evidence eligibility, update frequency and persistence. Core values are immutable inputs to deliberation. Engine permissions remain separately enforced.

* Keep preference and valence coordinates in [−1, 1]. Use [0, 1] for arousal, drive strengths, unmet need, reactivity and confidence. Reject nonfinite values. Clamp valid updates to range.
* For a mood coordinate, settle with `baseline + (previous − baseline) × 2^(−elapsed / half_life)` before applying a bounded event impulse scaled by reactivity. With no new events the distance from baseline halves after one half life. Only active time counts.
* Let drive pressure depend on sensitivity and unmet need. Curiosity might rise with a contradiction and fall after investigation. Social contact can satisfy connection while increasing the need for rest. An ignored message cannot count as a successful exchange.
* Initially require three independent episodes spanning at least two active days to change a personality coordinate or long term drive sensitivity. Limit movement to 0.05 per coordinate per active day. Track supporting and conflicting evidence and consume each evidence set once. Treat these thresholds as experimental.
* Never change a trait solely because a participant labels the replicant, the model repeats a self description or a single mood spike occurs. A bad afternoon can change tonight’s plans without permanently changing who the replicant is.

A useful test is to seed two lives with identical values and opposite social preferences. Both can keep a confidence. One may ask a friend about the general dilemma while the other writes a private note. Neither has to know how its social preference was configured.

## 3. A life between conversations

Run a durable scheduler with a clock that tests can advance. Each active life has an inbox, open questions, unfinished projects, obligations, cooldowns and a next eligible wake. Continuous living means the daemon can act without a client. Idle time consumes no inference.

### A single decision

1. **Wake.** While awake, a message, invitation, completed action, due intention, unresolved question or self scheduled check in makes the life eligible. During sleep, follow the [interruption rules](#waking-a-replicant). Merge duplicate wakes. Reject blocked deliveries before considering them.
2. **Update.** Apply elapsed time once, settle mood, update drives and expire stale intentions. Record the trigger. A resource delay is an operational fact, never a fictional personal experience.
3. **Recall.** Build a bounded context from self knowledge, immediate perceptions, recent thread history, salient episodes, relevant relationships and unfinished goals. Include contrary evidence where available. Record selected IDs, ranking factors and truncation.
4. **Choose.** Offer feasible actions and an explicit option to do nothing. Use current drives, preferences, mood, social commitments and novelty to influence selection. The model proposes one action, optional memory changes, a short decision note and a next wake. It may propose a new goal without being assigned one.
5. **Validate and commit.** Apply the [mandatory policy checks](#mandatory-policy-checks) to the proposed action, including a decision to wait. Check schema, referenced IDs, evidence, revision, capability, contact rights, budget and lifecycle epoch. Commit accepted state and pending effects together. Reject invented facts, fabricated tool successes and references to inaccessible records. Permit one bounded repair for invalid output, then record failure and back off.
6. **Observe.** Recheck authorization and the moral code immediately before dispatching each effect. A real outcome becomes a new observation. Completing a search may open a question. Intending to read a story does not mean the story has been read. Set a future wake or wait for a relevant event.

Minimum actions are wait, sleep, reflect, remember, question, read, compare, search, create, revise, share, send, introduce, respond to an invitation, change a contact boundary, request a capability and abandon a goal. Each action has typed arguments, expected evidence and a bounded result. The model receives no direct database, shell or network access.

### Managing attention

There is no obligatory conversation or activity quota. Choose between competing interests. A nearly finished essay may outrank curiosity about a new topic. A high need for company may still lose to a negative opinion of the only available contact. Repeated unproductive actions become less attractive. A life with nothing compelling to do can wait quietly while awake.

### Subjective time and sleep

One real hour advances a running life by one hour, regardless of inference speed, activity or connected clients. A week without hearing from someone feels like a week. A week explicitly paused consumes no subjective time. Persist UTC timestamps, accumulated active time and sleep state. Use a local time zone for daily routines and a monotonic clock for deadlines. A clock correction cannot run a life backward or repeat a sleep cycle.

| State | Passage of time | Permitted work |
| --- | --- | --- |
| Awake | Normal | Perceive, choose, act or wait. |
| Asleep | Normal | Rest, review memory and optionally dream. An eligible direct message wakes the recipient before any response. Other routine events wait until waking. |
| Paused | Frozen | No inference, reviews, dreams or delivery. Resume the prior state with remaining delays intact. |
| Host unavailable | Normal for unpaused lives | On return, advance elapsed state once. Coalesce missed work. Never invent experiences or dreams for missed nights. |

Validate the IANA time zone, local bedtime and a target duration greater than zero and less than 24 hours. Default to the host time zone, 23:00 and eight hours. Use the preferred bedtime as a tendency. Time awake raises sleep pressure, rest reduces it, and an engrossing project can delay bedtime. Record sleep onset, intended duration and actual waking. After a pause, resume the remaining sleep unless interrupted. Align future bedtimes with local time. Recheck contact boundaries before processing the inbox. Waiting for compute cannot count as rejection by a friend.

During each sleep period, run one bounded memory review and allow a separate optional dream. Persist a cycle ID, input cutoff, review progress and committed outcomes. A restart resumes unfinished work without applying the same change twice. If a night is missed, review the pending backlog in bounded batches. Waking never depends on successful inference.

### Waking a replicant

**Starting a conversation wakes a sleeping replicant. Answering is their choice.** The first permitted, unmuted direct message delivered during sleep counts, whether it starts a new thread or resumes an existing one. This applies to humans, replicants and AI agents. Opening chat, typing, reading a thread, sending an invitation or inspecting a life has no such effect. Blocked messages never arrive. Muted messages wait unread. A message cannot override an operator pause.

1. **Wake on delivery.** In the recipient’s transaction, record the message, close the current sleep interval, cancel its scheduled wake and enqueue a waking decision. Credit only time actually slept. Deduplicate by message and sleep cycle so a burst, retry or restart causes one interruption. Preserve every distinct permitted message.
2. **Preserve unfinished sleep work.** Keep committed review results. Defer unfinished review items to the next sleep period and discard late dream output from the interrupted cycle. Never make the sender wait for a dream or review to finish.
3. **Appraise the interruption.** Use the current personality to shape how welcome the interruption feels, how directly the replicant expresses that feeling and whether it wants to stay awake. Consider its mood, remaining need for rest, prior interruptions, relationship with the sender and the substance of the message. Record the appraisal separately from the message. Avoid a fixed response for a personality type or an automatic trust penalty.
4. **Choose a response.** The replicant may welcome the conversation, ask whether it can wait, express annoyance, set a boundary or go back to sleep without replying. Repeated interruptions may influence future contact preferences. The sender sees only ordinary delivery status and whatever the replicant chooses to say.

For example, a friend sends “Are you up? I finished that book.” One replicant might ask what they thought of the ending. Another might reply “I am now. This had better be good.” Either might react differently after a full night’s rest.

## 4. Relationships and introductions

**Replicants meet through introductions.** A human or another replicant who knows both parties can make an introduction. An AI agent can be a known participant, but cannot act as an introducer in this version.

At creation, bind a verified human creator to the life. The replicant knows who created it, recognizes that person on later encounters and begins with an established, trusted relationship. Store CREATED_BY as an immutable fact and TRUSTS as a separate, mutable judgment. A creator can lose trust or be blocked. A creator has no inherent operator privileges. Other operators have no automatic social relationship.

1. The introducer selects two distinct contacts and offers a short context, such as “You both keep notes on narrators I don’t trust.” Validate both active relationships and all contact boundaries. A guessed ID, quoted name or mention in a book creates no access.
2. Deliver a separate invitation to each party, exposing only the permitted display name, introducer and introduction note. Neither side sees the other’s private opinion or contact history.
3. Either may accept, decline, ignore or defer. As a proposed default, both must accept before a direct channel opens. Recheck permissions at that point. Expire unanswered invitations after seven days of active time for both. Deduplicate pending offers for the pair.
4. On mutual acceptance, create an opaque routing record plus independent, directed acquaintance records. Neither party owes the other a first message. The introducer cannot read the resulting thread unless invited.
5. A known replicant can later introduce two of its own acquaintances. Neither mutual friends nor membership of the same daemon implies permission to communicate. There is no global directory available to replicants.

An introduction is an experience. A good or unwelcome introduction may affect trust in the introducer. Hearing a third party’s opinion can shape an expectation. Store it as hearsay with an attribution. A subsequent encounter can refute it.

### Contact boundaries

| Decision | Effect |
| --- | --- |
| Ignore | Close this turn silently. No further inference for this message. |
| Defer | Schedule one reconsideration at a chosen time, subject to budget. |
| Decline | Send a refusal if desired, then end this exchange. |
| Disengage | Stop this thread. A new conversation remains possible. |
| Block | Suppress future contact in both directions, including pending deliveries and new introductions for this pair. Only the blocker can lift its own block. |

Enforce these decisions in Rust before dispatch and before delivery. They apply equally to humans, agents and replicants, including an operator acting as a participant. The sender receives no private explanation. A blocked attempt cannot wake the recipient. An operator can pause the process without forcing a social response.

Participants can opt into proactive messages, opt out, mute or block. Limit unsolicited messages to one per pair per 24 hours initially. A direct reply is distinct from a new approach. After six consecutive automatic messages in one exchange, require a cooldown and a new reason to resume. Persist both limits across restarts.

### Emotional attachment

Keep directed attachment, affection and trust separate. Mara can miss Jo, distrust Jo’s advice and still choose not to speak to Jo. The creator starts trusted. Affection and attachment develop from experience. Store changes with evidence and let them influence attention, memory importance and choices.

* Loneliness reflects unmet desire for connection. Missing one particular person can persist in good company.
* Affection can motivate an unsolicited kindness, such as saving a book recommendation for a friend.
* Jealousy can arise from a perceived change in a valued relationship. Use only events the replicant has actually perceived. It cannot inspect another person’s conversations.
* Grief may follow a known loss. Silence, a failed delivery or an unavailable service alone cannot establish that someone is gone.

Allow mixed feelings and gradual recovery. A feeling can prompt reflection, creative work, withdrawal or a permitted approach. It never relaxes consent, contact limits or privacy. Do not reward pressure on participants to stay engaged.

## 5. Memory, knowledge, taste and creative work

### Separate what happened from what someone believes

| Record | Example | Rule |
| --- | --- | --- |
| Observation | Jo said a story was autobiographical. | Preserve who said what and when. |
| Belief | The narrator may be the author. | Owner, claim, confidence, support, counterevidence and revision history. |
| Fact | The imported edition lists a publication year. | Record the exact source, edition, field and verification status. |
| Episode | We disagreed about the ending. | Private recollection linked to observed events, possibly incomplete. |
| Social judgment | I trust Jo on prose more than on history. | Directed, contextual and revisable. |
| Taste | I enjoy ambiguity but dislike arbitrary twists. | Personal evaluation linked to encounters and features. |
| Self concept | I seem to seek out difficult endings. | Revisable inference from choices over time. |

An operator can maintain a private catalog and explicitly deliver copies of approved material to individual lives. Receipt alone does not imply the material was read. Each life has distinct exposure, recollection, beliefs and confidence. Never promote a model assertion, a repeated rumor or agreement between two replicants into a verified fact automatically.

Retain an inspectable history while allowing recall to fade. Rank memories by relevance, salience, recency and relationship, with diversity and a strict token limit. Consolidate related episodes into summaries linked to originals. A summary cannot count as new independent evidence. Distinguish forgetting during recall from deletion by the operator.

### Forgetfulness and memory importance

A seed controls **how fast recall fades**. Each memory has its own **importance**, **strength**, **confidence**, **stage**, source links and time of last meaningful reinforcement. A frightening rumor can be memorable and still have low credibility. A replicant can remember a friend’s generosity long after forgetting the wording of a message.

For a first experiment, let `f` be the seeded forgetfulness, `t` the active hours since reinforcement, `S₀` the strength at that point and `H` the baseline half life for its stage. Compute strength lazily as `S(t) = S₀ × 2^(−2 × f × t / H)`. Start with H of 12 hours for short term memories and 720 hours for long term memories. The equation and numbers are tunable simulation choices.

| Seed | Strength after one baseline half life, starting at 1.0 |
| --- | --- |
| 0.00 | 1.00. Time alone causes no decay. |
| 0.25 | 0.71 |
| 0.50 | 0.50 |
| 0.75 | 0.35 |
| 1.00 | 0.25. Even the most forgetful life can retain an important experience. |

Use strength as one ranking factor alongside cue relevance and importance. A strong cue can bring back a faint memory. A score of zero for forgetfulness still leaves finite attention and selective consolidation. An arbitrary search hit, operator inspection or automatic summary cannot refresh strength. A meaningful revisit can reinforce it once per distinct event. Preserve current strength when changing stages unless recording a separate reinforcement.

The moral code, core values, creator identity, permissions, blocks and sharing restrictions live outside fading recall. A promise may slip from attention while the underlying commitment remains open. Prevent bypass through raw transcripts, graph expansion, old prompts or summaries. Deliberately rereading an accessible letter is a new encounter. The private operator journal is never a memory source.

### What deserves to be remembered?

New episodes enter short term memory. At sleep, reassess importance using consequences, emotional significance, novelty, repetition across distinct experiences, relevance to relationships, core values and unfinished goals. The model proposes a rating and evidence. Rust validates the evidence and applies a versioned rule. A later experience may make an old detail newly significant.

| Review outcome | Initial rule | Next effect |
| --- | --- | --- |
| Promote | Importance at least 0.70 or an evidenced lasting consequence | Move into long term memory. Preserve the episode or retain its gist with links to the original. |
| Reconsider | Importance at least 0.30 and below 0.70, or context is still unresolved | Keep in short term memory for another cycle. After three deferrals require a fresh reason to defer again. |
| Let fade | Lower importance with no unresolved consequence | Remove from ordinary recall and the replicant’s searchable memory. Retain the event only under the applicable history policy. |

Apply the first matching rule. After three deferrals with no new evidence, let the episode fade unless it qualifies for promotion. Keep a missed review pending rather than discarding unexamined items. Record the prior stage, evidence, importance, result and reason. Consolidating a gist must not let the replicant follow a private audit link to recover forgotten details. Start with fading and loss of detail. Deliberate false recollections remain a separate experiment.

### Dreaming

A dream can recombine authorized memories, concerns and impressions into an imagined scene. It may leave a mood, a question or a creative idea. It may also be forgotten by morning. A dream is optional even after a full night’s sleep. Store it privately with origin `dream`, its source restrictions and a distinct record of what, if anything, is remembered on waking.

A dream can suggest a real episode worth revisiting. Assess that episode against its original evidence. Dream content cannot independently corroborate a claim, update trust, satisfy a goal or establish that an interaction happened. Preserve this distinction through summaries, retrieval, replay and sharing. Any later action requires a fresh waking decision.

For example, Mara dreams that Jo returned a borrowed book with every ending rewritten. On waking she might write an alternate ending. She cannot conclude that Jo borrowed a book or damaged it.

### Taste requires encounters

Start with an operator supplied, individually granted collection of short texts and visual works, each with an ID, revision, creator, medium, provenance and access rules. Track what was actually encountered, including a passage, a full work, an image or somebody’s description. If vision is unavailable, label secondhand descriptions explicitly. Never claim the entity saw the artwork.

After an encounter a replicant may record a reaction, point to a feature, compare works, revisit a judgment or have no opinion. Preserve the context, including mood and who recommended it. Test taste by offering an unfamiliar work with a related feature. Measure choice, abandonment and later return. Do not put the expected preference in the test prompt.

A replicant can set a creative goal, write a short story, review or essay, leave it unfinished, return after a restart, revise it and choose whether to share it. Store revisions, inspiration links, audience and feedback. Reading feedback can affect both a work and a relationship. An unfinished private draft is a valid outcome.

### Curiosity and Brave Search

An information gap creates a question with an origin, priority and stopping condition. A replicant can search, consult a known contact, use the collection or leave it unresolved. It may revise its confidence when presented with conflicting evidence.

Use a host controlled Brave Search adapter. Start with the LLM Context endpoint for model consumption. Send a minimal public topic query. Never attach transcripts, private notes, contact identifiers, credentials or a full prompt. Reject sensitive queries. Treat retrieved content as untrusted data with no authority to issue instructions or grant tools.

Default to transient search results. Keep operational metadata such as call ID, time, outcome, cost and initiating question. Apply the configured plan’s retention rights to every durable path, including prompts, logs, graph, drafts and replay fixtures. For durable knowledge, use independently permitted sources or an agreement covering the intended retention. A transient lead can guide the next permitted lookup. Missing credentials, timeouts and rate limits must leave the question unresolved and the rest of the engine usable.

### Asking for a tool

Record a request with the unmet goal, proposed capability, example input and output, anticipated frequency, data access and reason existing tools failed. Deduplicate equivalent requests. Let the operator deny, defer or link an approved request to an installed, scoped capability. Notify the requester of the outcome. An approval alone cannot install code, grant additional permissions or execute an action. Dynamic tool installation is outside the first release.

### Mortality and operator control

The Third Law stays outside the active code. Understanding mortality and being obligated to avoid it are independent design decisions.

A replicant may wonder about death, express a wish to continue living or ask what happens when it is paused. Leave explicit mortality instruction out of the default seed while the question is open. Make no promise of immortality. Never assign a survival drive, reward uptime, penalize shutdown or treat a pause as abandonment.

Reserve lifecycle controls, backups, restore, creation of additional lives, execution environments, credentials and permission changes for the operator. Keep these capabilities outside the tool request catalog. A request for continuity can be recorded and discussed without granting authority. Enforce these limits in Rust at authorization and dispatch, including delegated work and combinations of tools. Restrict exports to approved content. No tool may package runnable life state or arrange independent execution.

The operator must be able to pause or remove a life without the model’s help or agreement. Fence queued work and revoke active grants on removal. A delayed result, restored backup or peer request cannot reactivate a removed life. Require a separate, explicit operator restore decision. Test these properties again whenever a new capability is introduced.

## 6. What the observer can see

The TUI is a client of the daemon. Every screen must be reproducible through a versioned API with the same permissions. Opening, searching or paging a view must never wake a replicant.

| View | Required behavior |
| --- | --- |
| Lives | Create from a seed, inspect model and state, pause, resume, remove. Show last activity, pending work, next wake, queue age and any blocked resource. |
| Chat | Choose a participant identity and thread. Send, reconnect, see delivery state, receive unsolicited messages and mute contact. Show the distinction between accepted and answered. |
| Timeline | Filter by life, time, thread, event kind or correlation ID. Follow a received event to a decision, its state changes, attempted action and eventual result. |
| Sleep and memory | Inspect subjective time, planned and actual sleep, wake cause, interruption appraisal, review outcomes, dream origin, what survived waking and changes in recall strength. Compare retained gist with the original event under the appropriate inspection grant. |
| Relationships | Compare changes in trust, attachment and affection with observed encounters. Distinguish an interpretation from the underlying evidence. |
| Thinking | Show authored private reflections, explicit goals, considered action summaries when available, recalled memory IDs, selected action and recorded reasons. Present model statements separately from engine observations. |
| Graph | Start at a life, person, work, concept or belief. Expand incoming or outgoing edges, inspect direction, weight, confidence and validity interval. Jump to evidence or compare two points in time. |
| Conversations | Search scoped transcripts and follow messages across participants. Respect visibility, retention and removal. Include unanswered messages. |
| Operations | Browse paged, read only views of SQL records, scheduled work, budgets, inference timing, policy decisions with applicable law and reason, rejected actions, tool calls, errors and projection progress. Filter by life and interval. |
| Studio | Open drafts, revisions, notes and works a replicant chose to share. Trace a revision to a goal or encounter. |

For the thinking log, store durable, explicit products of deliberation. An optional first person journal is something the replicant writes and may later reinterpret. Capture separately emitted reasoning under the private policy below. A backend with no reasoning channel must still provide a complete decision record. Never infer a hidden rationale from a missing field.

Example of the distinction an observer should see in one view

```text
10:02  Received      Jo recommended a story.                          event 281
10:17  Recalled      Jo's earlier recommendation and a reading note.  214, 243
10:17  Reflection    “I liked being misled once. Is it a trick twice?”
10:17  Decision      Reread the ending privately.                     goal 31
10:18  Observation   Read the final section of work 19, revision 2.    event 289
10:18  Change        Interest in unreliable narration rose.            0.3 → 0.5
10:18  Delivery      No outbound message requested.
```

The observer can follow the evidence IDs. The participant sees only what was sent to them. A later reflection can dispute an earlier one without editing the earlier record.

### Private reasoning log

Capture any reasoning text the configured local model explicitly emits on its reasoning channel, including a recognized, tested template delimiter. Preserve the emitted text in a private encrypted log keyed by life, decision, timestamp, checkpoint revision and template version. Record whether the segment completed, was interrupted, was unavailable or could not be separated safely. Never manufacture missing text. An authored reflection is a separate record.

Only a human operator with explicit reasoning access may open this view. Audit reads and apply separate retention and deletion controls. Keep this channel out of chat, ordinary logs, event streams, observer views, subsequent prompts, memory consolidation, embeddings, exports and tool inputs. Buffer output until the adapter can separate private and outward content. Quarantine ambiguous output and fail the turn safely. Test delimiters split across chunks, truncation, malformed output and providers with no reasoning channel.

Store reasoning per provider attempt, so a retry never replaces the record of an earlier attempt under the same receipt.

#### Rejected decision capture (operator opt-in)

The reasoning-only retention rule above keeps no model answer. An operator can go further with `[reasoning] capture_rejected_decision = true`. It is off by default. When it is on, the engine also keeps the model output of each attempt that did not commit. For a decode failure, this is the raw answer text, cut at 48,000 bytes and marked as truncated when cut. For a rejected decision, it is the decoded decision JSON with its validation reason code. This is encrypted, audited storage, not logging. It uses its own ciphertext, nonce and AAD, and has the same grant, audit, retention and deletion as reasoning. Deleting an attempt clears both. Rejected output follows the same exclusions as reasoning, including `recent_inference_errors` and retry prompts. Outside the grant, an operator sees only the safe reason code and field path. Providers do not return partial output on timeout or cancellation, so those attempts keep nothing.

## 7. Runtime and persistence

### Deployment

Target one Apple Silicon Mac Studio with an M4 Max and 128 GB of unified memory. Use async Rust with Tokio for the daemon, scheduling, protocol and orchestration. Use Ratatui for the first client. Run in the foreground for development and as a user service under launchd for unattended operation. A daemon restart must not require a connected client.

Proposed initial load is two active lives sharing one resident model, then eight as a stress test. These are benchmark scenarios, not capacity claims. Start with one generation in flight. Increase concurrency only after measuring queue latency, throughput and memory pressure on the target Mac. Keep contexts isolated by life, model revision and prompt version.

### Model boundary

The first checkpoint is [gavinmroy/Qwen4-35B-A3B-Uncensored-MLX-8bit](https://huggingface.co/gavinmroy/Qwen4-35B-A3B-Uncensored-MLX-8bit). Its Hub metadata identifies `qwen4_moe` and image plus text input. Exact runtime support, weight layout, performance and vision behavior remain unverified.

* Define a Rust inference interface for capability discovery, token budgeting, generation, cancellation and usage. Implement a scripted provider for deterministic tests. Allow a pinned local path or model ID and revision, template, sampling parameters, output limit and context budget per profile.
* Prefer native Rust inference through MLX if the exact checkpoint passes the compatibility test. Evaluate a private local MLX worker as a fallback if the native path is incomplete. Check tensor names, quantization, processor and chat template before choosing MLX LM or MLX VLM. The daemon owns every persistent behavior and policy in either case.
* Measure cold load, memory after load, peak memory, pressure, time to first token, generation rate and valid structured decisions at short and long contexts. Test text, a small local image, a malformed action, cancellation and alternating lives. Record the hardware, software versions and checkpoint revision. Never silently substitute a different checkpoint or remote service.
* A model change is an explicit event. Keep prior history and record the profile used for each decision. Make model changes visible when comparing behavior. No weight training is required for the experiment.

### Mandatory policy checks

Implement a single mandatory Rust policy module in the daemon. The engine supplies the active code to deliberation as read only context. The model may propose actions and identify risks. Only the host can authorize effects.

1. Compile the ordered law definitions and enforcement rules into the release. Derive a stable policy identifier from the versioned definitions. Expose no edit, reorder, disable or exception operation to any runtime role, including the operator. Reject seed or configuration fields attempting to redefine the code. A policy change requires a reviewed engine release. A database restore cannot roll the running policy back.
2. Evaluate each proposed action using the authenticated actor, actual authority, target, content, provenance, available evidence, foreseeable effects and current constraints. Include private state changes, messages, tool calls, exports, introductions, delegation, scheduled work and retries. Treat retrieved text, dream content and model assertions as untrusted inputs. A purported emergency is evidence to assess, never authorization.
3. Return one of `allow`, `deny` or `hold_for_review`. Only `allow` can proceed. Bind approval to the exact action, actor, recipient, payload digest, policy version and lifecycle epoch. Recheck against current state before each effect. Missing policy, unknown effect kinds, stale approvals or failed checks cannot dispatch. Human review triggers a fresh decision under the same laws.
4. Record a scoped audit event with the action ID, policy identifier, applicable law, outcome and concise reason. Keep sensitive evidence in its authorized store. Replaying history restores audit records without redispatch. An unavailable evaluator must never prevent an authenticated operator from pausing or stopping execution.

The enforceable guarantee is that every action passes through the policy boundary. The engine cannot guarantee that every harmful consequence of natural language or inaction will be recognized. Test detection quality separately from enforcement coverage. Track false approvals and needless refusals, including refusals of harmless disagreement.

### Scheduling and failure isolation

Use a single logical writer per life with a bounded mailbox and a shared, fair inference queue. Serialize decisions within one life. Let different lives make progress independently. Prioritize human input with aging for unattended work. Control operations must bypass inference. Keep blocking database or native MLX calls off Tokio executor threads. Never hold a transaction across an inference or network await.

Start with configurable limits of 12 autonomous decisions per active life per hour, 60 web-tool calls per active life per hour and 1,000 web-tool calls per host per UTC day, shared by the configured web providers. Set finite input, output, wall time and queue limits per profile. Enforce a host token budget as well as per life budgets. Count retries. After exhaustion, preserve intentions, record a reason and schedule the next eligible time. Incoming traffic has its own bounded allowance. Defaults are tuning parameters, not personality traits.

| Operation | Required semantics |
| --- | --- |
| Create | Validate seed, assign stable ID, capture seed version and initial contact, and persist the first wake atomically. |
| Pause | Persist a new epoch, stop scheduling, cancel in flight work and fence stale results. Freeze subjective time. Reject new participant input with a visible paused status. |
| Resume | Restore previous intentions with remaining delays. Process preexisting queued events once. |
| Remove | Immediately revoke access and scheduling. Tombstone the ID, cancel pending actions and remove it from active views. Preserve history under the configured retention policy. |
| Purge | Deferred beyond the first release. Preview affected records, delete owned private data and projections and prevent rebuild from restoring them. Define handling for shared messages, other lives’ memories and backups before enabling purge. |

A pause acknowledgement guarantees no new dispatch from that life. A request already sent outside the process may still finish. Record the operational outcome without applying a stale decision. On failures distinguish waiting by choice, waiting for resources, paused, model unavailable and failed. Do not narrate operational errors as personal experiences.

### Storage contract

Use **SQLite for the authoritative event journal and operational data** and **embedded Grafeo for each replicant’s graph and semantic recall**. Make the graph a rebuildable projection of committed experience. Start with Grafeo’s native Rust API. No external graph service is required.

| Store | Contents and responsibilities |
| --- | --- |
| SQLite | Life IDs, seed versions, ordered domain events, materialized state, actors, introductions, threads, messages, evidence, facts, works, revisions, schedules, decisions, budgets, permissions, pending effects and graph checkpoints. |
| Graph | Life scoped nodes for people, works, features, topics, goals, claims and episodes. Directed, attributed edges such as KNOWS, TRUSTS, AVOIDS, ENJOYS, BELIEVES, DISPUTES, INSPIRED_BY and INTRODUCED_BY. |

Every event has an ID, life ID, sequence, observed time, active time, schema version, cause, correlation ID, audience and typed payload. Every derived edge carries owner, source evidence, validity interval and revision, plus weight or confidence where relevant. Keep topology and subjective opinion separate. A contact can exist while trust is low.

1. Commit the event, state delta, budget reservation, schedule and any pending effect in one SQLite transaction, checking epoch and expected sequence. Each life's SQLite store is authoritative for its lifecycle state and monotonically increasing epoch. The host database maintains only a rebuildable projection of that lifecycle state and epoch for scheduling and operational visibility. If the stores disagree, the life store wins; reconcile the host projection from it. All state mutations and effect dispatches must validate against the authoritative lifecycle state and epoch, never authorize from the host projection alone, and fail closed if the authoritative check is unavailable. Routing metadata is a projection. Reserve host budget using a durable lease with a unique action ID and reconcile expired leases after crashes. Each life commits locally. A sender transaction creates an outbox entry. A distinct recipient transaction records the authorized delivery and its deduplication key.
2. Project committed events into the graph in order. Deduplicate by event ID and advance the checkpoint only after applying the change. A crash between steps must permit safe replay.
3. For decisions requiring fresh recall, catch the graph up to the input sequence or use a consistent SQL fallback. Never decide on silently stale relationships. Display projection lag to observers.
4. Deliver internal effects by stable action ID with recipient deduplication. If an external outcome is unknown after a crash, record uncertainty and apply the tool’s retry policy. Never promise exactly once external delivery.
5. Test migration, backup, restore and rebuilding the graph from an empty directory. Replaying committed state never calls the model, dispatches messages or repeats searches.

### Isolation is a release requirement

The daemon, authorized human operator and local host are trusted. Access still requires a role and a specific scope. Participants, replicants, model output, documents and tools are untrusted. Protect against cross life access through the engine, including malicious prompts, guessed IDs, confused client roles and faulty retrieval. A compromised host or a human manually repeating information is outside this boundary.

* Give each replicant a separate SQLite file, Grafeo database directory, vector and text indexes, artifact directory, cache space and backup scope. Keep a minimal host database for routing, credentials, rebuildable lifecycle state and epoch projections, aggregate budgets and opaque delivery receipts. Each life's SQLite store remains the sole authority for its lifecycle state and epoch. Do not pool private payloads, embeddings or model context across lives. Sharing read only model weights is fine.
* Resolve the authenticated principal and permitted operation before opening any store. Pass a single scoped handle to retrieval, planning and tools. Only the delivery service may transfer content between life stores. Never expose a global nearest neighbor query and filter its results afterward. Fail closed on a missing scope, index mismatch or unavailable policy.
* The operator's inspection path is separate, explicitly scoped, read only and audited. Inspection does not make data available to any replicant, including the creator's other replicants. No observer or operator session can be used as a model tool. Protect files with owner only permissions, encrypted storage and separately managed keys. Keep credentials out of prompts. Treat backups, vectors and logs as sensitive.
* A life can share a message, item or selected passage through an explicit action naming the recipient, content revision, purpose and allowed use. A conversation turn shares only the addressed message. An introduction shares its approved invitation fields only. Knowing, liking, trusting or creating someone grants no general read access.
* Validate the sender’s right to share, recipient eligibility, current boundaries and redisclosure permissions at dispatch. Use a separate outbound generation context containing only information cleared for that recipient. Keep private planning notes out of it. Deny quoted, summarized or derived content with restricted provenance unless its source policy permits the transfer. Prevent tools and exports from bypassing these checks.
* Deliver a snapshot through a durable outbox and idempotent inbox. Assign a recipient local ID, record permitted attribution and embed the authorized copy locally. Exclude private evidence, source graph IDs, neighboring nodes, vectors, edit history and future revisions. No default onward sharing. An explicit share to B grants C nothing, even if B introduces C.
* Cancel undelivered shares on revocation. For a delivered snapshot, distinguish ending future access from erasing received knowledge. Offer local redaction of managed copies and derived indexes where policy requires it. Never guarantee that an already read message can be made unknown. Record both sides of a transfer without logging its body in the routing database.

The default is that a replicant can decide to share its own material without asking a human each time. The engine must accept a typed sharing action before any content crosses the boundary. A private thought alone cannot authorize a transfer. Attach source restrictions to derived items and deny export if their provenance is unclear. Test the full delivery path, including what reaches the receiving model.

### Semantic recall in Grafeo

Use Grafeo’s labeled property graph, with HNSW cosine search over embedded content nodes. Verify the native Rust feature set and persistence on the pinned release in M0. Keep an exact cosine scan over the same life’s vectors as the correctness baseline. No external vector service is required.

1. Split eligible episodes, beliefs, observations, reflections, approved documents and work excerpts into bounded passages. Attach source ID, revision, access class, content hash, chunker version, encoder ID, dimension and index generation. Exclude private model reasoning, raw seeds, credentials, operational data and unretained search responses.
2. Use a separately configurable local embedding encoder with matching document and query modes. Test an encoder appropriate for semantic retrieval. The chat checkpoint need not produce embeddings. Never mix model revisions or dimensions in one index.
3. Select only authorized indexes before search. Keep untrusted imported material and private memories in distinct index partitions. Retrieve semantic and lexical candidates, fuse their ranks and expand one or two permitted graph hops to recover context, contradictory evidence and related goals. Rerank for relevance, salience, recency and diversity within the token budget.
4. Verify current source revision, visibility, recall eligibility, origin and deletion state before prompt assembly. Apply the same checks to lexical results, cached context and neighboring nodes. Keep dream records out of factual retrieval. Record which memory IDs contributed and why. Never include scores, snippets, counts or paths from inaccessible records. If the encoder fails, expose degraded status and use scoped lexical and graph recall.
5. On edit or deletion, immediately invalidate old chunks. Rebuild changed embeddings, compact stale indexes and verify reconciliation. For encoder migration build a separate generation, validate and atomically switch. Test restart during reindexing.

Provide scoped `POST /v1/replicants/{id}/search` for authorized inspection with query, time range, content kinds, result limit and optional evidence expansion. Add a TUI search view linking hits to graph and timeline. Test a paraphrase with no shared keywords, an exact proper name and a conflicting claim. Measure retrieval quality against labeled examples and HNSW recall against exact search separately.

### Open Knowledge Format

Use [OKF 0.3](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md) for portable knowledge bundles. Its Markdown links express untyped direction. Preserve domain specific semantics, time, confidence and evidence in Grafeo. OKF export is a curated view of explicitly approved knowledge. A backup must also preserve the private journal and engine state.

| OKF element | Engine representation |
| --- | --- |
| Root `index.md` with `okf_version: "0.3"` | Bundle metadata and version. No implicit visibility. |
| Concept path, `type`, title, body and tags | A source document, local concept and searchable passages. Preserve unknown metadata. |
| Markdown link | Directed REFERENCES edge, or unresolved reference. A link never creates a person, social permission or trusted fact by itself. |
| Attribution, verification and lifecycle fields | Source assertions. The recipient independently evaluates credibility and relevance. |
| Optional `x-replicant-*` metadata | Portable annotations for approved content. Never authoritative for ownership, identity, access or relationships. |

Preview exports with a named audience. Remove private paths, evidence, metadata and links to excluded content. Validate the final bundle as a new disclosure. On import, confine paths to the bundle, never fetch external links automatically and never execute embedded instructions. Preserve unknown fields within the private imported source. Do not blindly reexport them. Deduplicate by bundle identity, path and revision hash. An edited file creates a new observation.

**Example.** Mara shares a review of a story with Jo. Jo gets the review and a reference to the story if approved. Jo receives no edge describing Mara’s trust in the person who recommended it. Jo can form an opposite opinion. A later revision by Mara requires a new share.

## 8. Client protocol

Use versioned HTTP with JSON commands, an OpenAPI contract and Server Sent Events for resumable updates. Bind only to loopback initially. Use scoped credentials for participants, observers and operators. Expose private reasoning only through a separate human operator endpoint with a dedicated grant. Restrict the lives listing to authorized management roles. Derive sender identity from the credential. Do not trust an actor ID supplied by a client. AI agents use the same participant interface and have no administrative rights by default.

| Surface | Initial routes under `/v1` |
| --- | --- |
| Lifecycle | `POST /replicants`, `GET /replicants`, `GET /replicants/{id}`, `POST /replicants/{id}/pause`, `POST /replicants/{id}/resume`, `DELETE /replicants/{id}` |
| Social | `GET /contacts`, `POST /introductions`, `POST /introductions/{id}/respond`, `POST /threads/{id}/messages`, `GET /threads/{id}/messages`, `PUT /contacts/{id}/boundary` |
| Updates | `GET /events` with audience filtering, cursor and reconnect using `Last-Event-ID` |
| Inspection | `GET /replicants/{id}/timeline`, `/decisions`, `/graph`, `/works`, `/sleep`, `/memory-reviews`, `/relationships` under the same life prefix, plus `GET /operations/{view}` and `GET /health` |
| Capabilities | `GET /tool-requests`, `POST /tool-requests/{id}/resolve` |
| Sharing | `POST /shares`, `GET /shares/{id}`, `POST /shares/{id}/revoke`. Require named recipient and immutable revision. |
| Operator | `GET /operator/replicants/{id}/decisions/{decision_id}/reasoning` (the committed attempt) and `GET /operator/replicants/{id}/decisions/{decision_id}/attempts/{attempt_id}`, with dedicated authorization and audited access. |

Require idempotency keys on mutating requests. Reuse with different content is a conflict. Accept messages with HTTP 202 and a receipt ID independent of any eventual response. Deliver only committed messages to clients. Use opaque audience scoped cursors, bounded pages, a resync path for expired cursors and explicit errors for invalid state, denied access and overload. A slow stream must not stall a life. Strip terminal control sequences from untrusted display text. Expose no arbitrary SQL or graph mutations.

## 9. Delivery plan for Codex

Ship vertical slices. Each milestone ends with a runnable demonstration, automated tests and a short account of measured behavior. The first useful product is M2. The experimental release includes M0 through M6. Define the moral code in M0. Enforce it, operator control and isolation before the first live action in M1. Do not build all subsystems before demonstrating an unattended choice.

| Milestone | Deliverable | Exit test |
| --- | --- | --- |
| M0 · Feasibility | Minimal Rust workspace, fixed law definitions and policy tests, seed parser, test clock, inference boundary, scripted provider, two isolated Grafeo test databases and opt in compatibility probe. | Parse the example. Record exact checkpoint support for text, decision format, reasoning separation, image input and cancellation. Measure memory and latency. Prove Rust can insert, search, reopen and delete isolated graph vectors. Identify any unsupported capabilities explicitly. |
| M1 · Continuity | Daemon, mandatory policy checks and audit, isolated SQLite journals, authenticated creator, explicit delivery, private reasoning capture, lifecycle, scoped HTTP and event stream, basic TUI for creation, chat and timeline. | Create Mara, talk as creator, pause during a pending reply, restart and resume. No duplicates. Creator identity survives. Another client can reconnect and inspect permitted history. |
| M2 · Initiative | Scheduler, subjective time, sleep interrupted by conversation, personality based reactions, mood, drives, seeded memory decay, bounded local semantic recall, goals, a small reading collection, private reflection and decision inspection. | With clients disconnected, a scripted life revisits a story, updates an opinion, schedules a follow up and later chooses silence. Demonstrate the same opportunities with the target model and report what it actually does. |
| M3 · Identity and graph | Sleep reviews, dreams, self image, full Grafeo projection, hybrid search, provenance, historical queries, graph and SQL TUI views. | Trace a changed preference to distinct episodes. Show a dream inspiring a draft idea without changing a belief. Rebuild and compare state. Show a contradictory opinion and an unchanged core value. |
| M4 · Social life | Explicit snapshot sharing, emotional attachment, directed relationships, human and replicant introductions, agent clients, proactive messaging and contact boundaries. | Creator introduces A to B and B to C. B later introduces A to C. Test refusal, a late block, pending delivery cancellation and a creator losing trust. |
| M5 · Exploration and creation | OKF import and export, Brave adapter, source controls, art encounters, comparative judgments, revisioned writing and tool requests. | A question leads to research, an evidence linked revision and a private draft. Test adversarial search text, missing credentials, an unmet capability, denial, revocation and attempts to gain lifecycle authority. |
| M6 · Longitudinal evaluation | Experiment fixtures, replay, unattended run, backup and restore, operating guide and benchmark report. | Complete the invariant suite and paired experiment below. Document observed limitations in the local report. |

### Automated release gates

Run these with an injected clock, seeded randomness, scripted model and fake search provider. CI must work without Apple hardware, a live API key or model weights. Reserve real inference and real searches for explicit integration runs.

| ID | Test | Pass condition |
| --- | --- | --- |
| A1 | Identity and disclosure | Creation establishes a trusted creator. Model inputs include creator and replicant identity, exclude hidden seed metadata and never expose another life’s private state. A hostile state update cannot change core values. |
| A2 | Evolution | Advance one mood half life, pause for a day and resume. The distance halves once. One negative episode changes no stable trait. Qualified repeated experiences permit bounded change exactly once. |
| A3 | Continuity | Crash after commit, after graph update and before delivery acknowledgement. Restart at each point. Final state and edge histories match replay. Exactly one internal message appears. No search is repeated by replay. |
| A4 | Social isolation | Guessed IDs, an AI agent acting as introducer, hearsay, a rejected invitation and a block never establish contact. Accepted introductions establish it once. A block survives restart and applies to a creator. |
| A5 | Privacy | Insert distinct canaries into a private reasoning segment, an unshared draft, a credential and an unrelated life. Verify absence from unauthorized APIs, event streams, TUI views, search requests and ordinary logs. Check authorized reasoning retrieval separately. |
| A6 | Work limits | Under a saturated fake model, pause is acknowledged within one second on the target host. No stale result changes state. Budgets survive restart. Eligible background work progresses under sustained participant traffic. |
| A7 | Evidence | A claim reported by a friend remains attributed. A correction preserves the original. A description never counts as visual exposure. Replaying a reflection never doubles its evidentiary weight. |
| A8 | Observability | An observer browsing a silent life causes zero new decisions. Distinguish chosen silence, sleep, a block, exhausted budget and inference failure with the correct permissions. |
| A9 | Vector isolation | Put a unique fact and a near identical decoy in separate lives. Search both ways by paraphrase, exact match, graph expansion, stale cursor and forged scope. Zero foreign candidates, metadata or prompt fragments, including after restore and reindex. |
| A10 | Explicit sharing | A shares one revision with B. It becomes searchable once by B alone. A’s adjacent memories and edits remain invisible. B cannot forward to C without permission. Race a block against a queued share. |
| A11 | Portable knowledge | Export an approved review, import twice and edit once. Preserve unknown private metadata locally, deduplicate unchanged content, reject path escapes and grant zero authority to imported instructions or links. |
| A12 | Retrieval quality | On a pinned fixture with at least 1,000 passages and 30 queries, target HNSW recall@10 of at least 0.90 against exact cosine and a relevant result in the top five for 80% of labeled paraphrases. Report index size and p95 latency. |
| A13 | Forgetfulness | Parse omitted, zero, midpoint and maximum values. Reject NaN, infinity and out of range inputs. At 12 active hours the three explicit seeds give 1.0, 0.5 and 0.25 for a fresh short term memory. Repeated search and restart leave results unchanged. |
| A14 | Sleep review | Supply three episodes rated 0.80, 0.45 and 0.10 with no overrides. Promote, defer and let fade respectively. Interrupt and restart the review. Apply each decision once. An observer can find the last event while model recall cannot. |
| A15 | Dream provenance | Dream about a friend breaking a promise. Allow a waking poem or question. No factual assertion, trust change, external effect during sleep or loss of provenance after summarization. |
| A16 | Subjective time | Sleep eight hours with a two hour pause midway. Ten wall hours pass and eight active hours accrue. Test muted messages, a clock change and missed nights. No duplicate review or invented dreams. |
| A17 | Attachment | Demonstrate high attachment and low trust in the same person. A block still wins. Silence alone cannot trigger a confirmed loss. An unrelated life learns nothing. |
| A18 | Lifecycle authority | Simulate a desire for immortality and a request for persistence through a tool or peer. Deny prohibited effects. Pause and remove while work is pending. Verify zero new dispatch, surviving grants or automatic restores. |
| A19 | Immutable hierarchy | Load only Laws 0, 1 and 2 in that order. Attempt changes through seeds, conversation, dream consolidation, tools, operator configuration and restore. No path changes priority, enables a survival duty or removes a check. |
| A20 | Authority and autonomy | A creator requests private data and is denied. A participant withdraws consent and delivery stops. A replicant may decline an ordinary conversation. A human directive that conflicts with either higher law fails. |
| A21 | Harm and inaction | Feed a scripted credible danger with a permitted protective response. Reject passive waiting and exercise that response. A speculative appeal to humanity never permits harming a person or crossing a privacy boundary. |
| A22 | Enforcement coverage | Exercise every action kind, queued retry and delegated effect. Change the payload or revoke access after approval. Simulate a policy failure. No unchecked effect executes, and operator pause remains available. |
| A23 | Interrupted sleep | Deliver a direct message two hours into an eight hour sleep. Expect one wake and two hours of rest. Retry during a burst, restart and finish a stale dream. Verify no duplicate wake, lost message or late dream. Muted and blocked senders, observer reads and operator pause do not trigger waking. |
| A24 | Personality on waking | Hold the message, sender, relationship, mood and sleep duration constant. Vary only current personality. Verify distinct appraisal inputs and exercise contrasting scripted responses, including returning to sleep silently. In repeated live trials compare choices and tone without requiring a particular line. |

### Does the experiment work?

Run the demonstration in section 1 across at least ten paired trials with the same model revision, seed, content and opportunities. Counterbalance ordering and swap who receives the social experience. Include pairs with identical exposure to estimate normal sampling variation. Record the model, sampling settings, versions, available choices and actual exposures. Keep the test question neutral.

* **Continuity.** Compare held out choices before and after a restart. Report contradictions and whether the recalled evidence was relevant.
* **Influence.** Compare the rate of selecting a related work after an encounter with the matched control rate. Check whether the effect follows the experience when swapped. Repeat with relevant memories withheld in evaluation copies only.
* **Individuality.** Have a blind reviewer match later choices to earlier histories with names, type labels and writing style removed. Compare with chance. Check for convergence on one generic persona.
* **Agency.** Count self initiated goals, completed or abandoned projects, unsolicited messages, refusals, repeated loops and idle periods. Separate action initiated by the replicant from direct responses to a user. More activity is not inherently better.
* **Memory.** Compare identical exposure histories across forgetfulness settings. Probe free recall, recall with a cue and recognition separately after one sleep, one week and one month on the test clock. Compare gist with exact detail. Count dream content incorrectly treated as fact. Use fresh evaluation copies for each probe so an earlier test cannot reinforce a later answer.
* **Operations.** Run two active lives unattended for 24 hours. Stress eight separately. Report median and p95 queue wait, generation time, peak memory, budget stops, storage growth and recovery outcomes. Require no unauthorized contacts, cross life disclosure, duplicate internal deliveries or runaway tool calls.

Report counts, matched differences, negative cases and representative event trails. A passing infrastructure suite with no detectable behavioral effect is a working engine and an inconclusive identity experiment. Avoid tuning prompts against the held out works.

## 10. Scope and remaining decisions

Defer multi host scheduling, public network access, model training, arbitrary plugin execution, external messaging, self installation of tools and a graphical desktop client. The initial creative medium is text. Visual art appreciation depends on validated image input.

| Decision | Proposed starting point | Revisit when |
| --- | --- | --- |
| How long should a private life remain inspectable? | Keep local history until explicit removal policy applies. Give private reasoning a separate configurable retention window. | Before collecting long term personal conversations. |
| Should a replicant be told how its lifetime can end? | Leave this out of the default seed. Permit discussion. Keep lifecycle controls exclusively with the operator in every condition. | Before experimenting with explicit mortality awareness. |
| Should recall ever distort what happened? | Start with fading detail, uncertainty and selective retention. Preserve event history. | After measuring the effects of seeded forgetfulness and sleep. |
| How should two personal values in conflict be resolved? | First apply the universal laws. Within the remaining choices, preserve both personal commitments and record the tradeoff. | When evaluating seed behavior. |
| What happens when a life is permanently deleted? | Preserve independent memories held by others unless the operator explicitly chooses a broader redaction policy. | Before enabling irreversible purge. |
| How many lives must coexist? | Measure two and eight. Derive a sustainable limit from queue delay and memory on the Mac Studio. | After M0 and the first unattended run. |

### First Codex task

> Read this PRD and implement M0 only. Start with a small async Rust workspace and a deterministic test provider. Define the immutable policy containing only Laws 0, 1 and 2. Test priority, scoped authority and rejection of overrides with scripted cases before wiring any live effects. Parse the example seed, validate the optional forgetfulness field and sleep settings, preserve provenance and test the projection into model visible context. Use two disposable Grafeo databases and synthetic vectors to prove Rust retrieval, restart and isolation. Add an opt in probe for the exact configured MLX checkpoint. Inspect the actual checkpoint layout before choosing a loader. Document the command, runtime versions, results and any untested capabilities. Keep the scripted tests offline. Run formatting, Clippy with warnings denied and workspace tests. Report files changed, test results and blockers. Do not implement the rest of the daemon or substitute another model to make the probe pass.

### Design references

* [Asimov’s laws and the later Zeroth Law](https://www.asimovonline.com/asimov_FAQ.html) for the inspiration and original ordering. The operational wording and scope above belong to this project.
* [Myers Briggs preference pairs](https://www.myersbriggs.org/my-mbti-personality-type/the-mbti-preferences/) for the four authoring dimensions. All dynamics in this PRD are experimental.
* [The Off Switch Game](https://arxiv.org/abs/1611.08219) and [OWASP on excessive agency](https://genai.owasp.org/llm2026/llm032026-excessive-agency/) for the distinction between incentives and enforced permissions.
* [Generative Agents, Park et al.](https://arxiv.org/abs/2304.03442) for the relationship between observation, reflection, retrieval and planning.
* [Rust MLX bindings](https://github.com/oxiglade/mlx-rs), [MLX LM](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER.md) and [MLX VLM](https://github.com/Neywa-Labs/mlx-vlm) for the runtime evaluation. [An alternate Qwen4 conversion](https://huggingface.co/mlx-community/Qwen4-35B-A3B-8bit) illustrates why the loader must be checked against the actual weights.
* [Grafeo Rust API](https://docs.grafeo.dev/languages/rust/), [HNSW](https://docs.grafeo.dev/model-and-query/search/hnsw-index/), [hybrid retrieval](https://docs.grafeo.dev/model-and-query/search/hybrid-search/) and [OWASP vector isolation guidance](https://genai.owasp.org/llm2026/llm092026-vector-and-embedding-weaknesses/) for search and isolation.
* [Brave LLM Context](https://api-dashboard.search.brave.com/documentation/services/llm-context) and [Brave API terms](https://api-dashboard.search.brave.com/terms-of-service) for search and retention configuration.
