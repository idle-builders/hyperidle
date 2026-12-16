# Phase A (T-tgc2d5) review, round 1 — 2026-12-16

PR #676, commit 0c0d07e4f. Gates (check, lint, unit) pass; the goal is not reached. Lead + Codex review.

Blocking:

1. **Migration 0125 moves no data.** Creates empty `follows`/`workflows`, deletes every `subscription` inbox row, drops `subscriptions`. Needed per plan step 11: person rows → follows (ids kept), agent rows → workflows (ids kept; team = agent's first team else global; name from prompt doc title else trigger words; filter `{objectId}` if set; steps `[{who:{agentId}}]`; unfiltered `task.changed`/`thread.message` rows paused), prompt docs re-parented to `workflow` (else `doc_parent_kind_ck` fails on real data), `plugin_contributions` re-kinded (DB rejects `workflow` today), RAISE guard for human schedule/prompt rows. `migrate.integration.test.ts:165` allowance permits the loss — must assert rows move.
2. **No workflow creates a task.** `workflow-fire.ts:87` and `workflow-clock.ts:60` call `editTask({add:[…]})`; `edit_task` takes flat fields and has no `assignTo`. Must pass title, teamId, description (prompt body + one line of what fired), sourceDocumentId, state `accepted`, and `startRun`+`program` or `ownerAgentId`. Unit tests mocked `editTask`, so it never ran.
3. **No team boundary.** Firing checks neither team reach nor `createdAt < change.at`; a Team A task edit fires Team B's workflow. `search_workflows`/`edit_workflow` don't check the caller is in the team; `agentId` filter ignored; only the first `teamIds` entry used.
4. **Loops.** Guard skips only system `task.created`. Plan: skip changes to tasks `startedBy === SYSTEM_ACTOR_ID` (incl. the thread made for them) and changes by the step's own named agent.
5. **Clock** creates the task before advancing `next_run_at`; plan says advance first (restart / two clocks → double fire).
6. **Person notifications regress** vs `origin/main` `subscription-fire.ts`: "Something I follow changes" gate (`hearsFollows`) removed, human-only guard removed (agents get follows), system thread notices now hidden from people, broad + object follow give two rows for one edit. Restore main's person behaviour exactly; follows are person-only (`edit_user` refuses follows for agents). Rewrite `user-subscription-seam.integration.test.ts` for the new model rather than relaxing guards.
7. **Plugins.** `plugin.json` files (document-management, demo team-habits, e2e release-notes) still say `subscriptions` → parse to zero workflows; `compose.ts:397` drops the filter. "Task finished" entries get `filter {state:"done"}`.
8. **Runner DB.** No migration deleting pending `agent_session_requests` with `source_kind 'subscription'`; `runtime.ts:613` throws on them.
9. **Validation.** Invalid cron, unknown program, missing agent all save; state filter accepted on non-task events; `objectId`+`state` together rejected (must be allowed); saving a prompt returns `documentId: null`.
10. **UI.** `People.tsx:657/1049`: agent side still saves follows, schedule dropped, next run hardcoded `null`.
11. **Leftovers.** Docs (agent-layer/return-gate, objects/user + session, product/*, architecture/*), CLAUDE.md tech-stack line, `context-assembly-prompt.test.ts` + old prompt assembler, eval comments, `framework/db/src/__tests__/migration.integration.test.ts` expects `subscriptions`, untracked `hyperidle-pg-backup-*` dirs in the worktree.

Proof still owed after fixes: a real run on the running app (server + runner + real Claude/Codex) for the schedule-program and done-filter-agent signs.
