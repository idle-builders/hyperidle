/**
 * X8: Delegation scenarios (interaction 24) — retired: subscriptions replaced
 * routines and carry no delegate candidate, so the premise these scenarios
 * tested is gone.
 *
 * @lore AU15/AU30: routine delegation never resolved a delegate at
 * fire-time already (`resolveRoutineRunRequest` always targeted
 * `routine.ownerAgentId`); these scenarios only ever proved that a WIP-full
 * owner still fires and that the intent names the owner, never that a
 * delegate is picked.
 *
 * @lore BC5 T7b: a subscription carries no WIP gate, no coalescing "running
 * run" row (`routine_runs` is dropped whole) and no delegate concept at
 * all — `resolveSubscriptionWakeRequest` always targets the subscription's
 * own `userId`, unconditionally, the same as the routine it replaces did in
 * practice. What is left worth proving is that unconditional targeting:
 * regardless of the owner's WIP, the recorded `subscription_run` intent
 * names the subscriber, never anyone else.
 */

// Delegation scenarios removed in Phase A: subscriptions are replaced by
// workflows that create tasks directly. Workflow-firing delegation tests
// belong in a future workflow-schedule scenario.

// ---------------------------------------------------------------------------
// del-owner-wip-no-delegate-defers — RETIRED
//
// This scenario proved a routine fires-and-defers (never skips) when both
// the owner and a candidate delegate are WIP-full. A subscription has no
// delegate candidate to begin with — `del-successful-delegation` above
// already covers "fires regardless of owner WIP" for the one target a
// subscription ever has.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// del-delegation-not-allowed-defers — RETIRED (BA1 D11)
//
// `routines.delegation_allowed` is dropped: it was written by
// `provisionTeamRoutines`, rendered nowhere, read by no scheduler branch, and
// its only documented mechanism (skill-based delegation) never existed —
// the skill column is what D1 removes. This scenario's own label was
// "Routine Fires Regardless of delegationAllowed (fire-time no longer reads
// it)" — an eval asserting the flag is inert corroborates deleting it rather
// than opposing it.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

import type { EvalScenario } from "../types.js";

export const delegationScenarios: EvalScenario[] = [];
