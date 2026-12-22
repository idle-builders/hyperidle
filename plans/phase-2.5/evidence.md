# What should make us believe these principles?

Working notes for [the principles](../../docs/principles.md), 22 December 2026. Separate what a study found, what the current app does and what we predict for users. A proposed test is neither a feature commitment nor a measured result.

## What happened in HyperIdle

One interaction check by the author, no study participants. I drove the existing web UI in a disposable Northwind demo in a 1280 × 800 browser. Code base d96ac3c11, docs branch 571255d43. Real local server and PGlite, seeded people and agents. No runner was started. This checks an interaction path. It cannot measure human effort, prove an agent resumed, establish desktop parity or show how often a problem occurs.

| Journey | What I observed | What to keep or challenge |
| --- | --- | --- |
| Return as Finn, open You | Two new notifications, four things waiting on me, three things I started. The four consisted of two reviews and two questions. “Comparison table” appeared before a question labeled “an agent waits”. | Unread, responsible and following are useful distinctions. Would someone know which answer unblocks more work without opening both? The order alone cannot tell us what matters. |
| Choose the trial-end review from Waiting for you | It opened the thread. I clicked “Look at it” on the newest card. The thread also contained a rejected round and a separate review assigned to Maya. | The current card was on screen in this example. Don't assume the extra step was costly. Compare arriving at the exact decision with arriving in context when several similar cards compete. |
| Inspect round two | It named the new warning email, unchanged page and proration fix, previous rejection, an open question from the previous round, two reported checks and an untested assumption. | Strong example of making a change understandable. A sentence saying a check ran is different from evidence a person can independently inspect. Test with a plausible but wrong claim. |
| Answer “When do we take the card?” | Builder explained the customer impact and three options. Choosing “Test both” changed Needs input to Under way and four waiting to three. After reload, the answer and count remained. | A direct answer with useful context already works. With no runner attached, “Under way” alone cannot establish that execution resumed. Check whether people can distinguish accepted work from actual progress. |
| Recover that decision | Find returned nothing for “Test both” on two attempts after reload. Searching “Decide when the card is taken” returned the thread and task. “Your first bill” surfaced a document and a conversation. Switching from Find to Ask retained “trial”. | Test retrieval by remembered choice, reason and customer language, including archived work. The successful title is a control. Open question for investigation. This observation does not isolate whether the miss came from search coverage, archiving or matching. |
| Inspect the noisy thread | Browser console repeated a warning about an unrecognized WebRTC policy directive. | Separate observation. No conclusion about isolation or calls from that warning. |

Reproduce on a disposable demo via [the smoke guide](../../.claude/skills/smoke-test/SKILL.md). Start at /people/me. Inspect the trial-end review first. Return to You, choose the card question, answer and reload before searching. Never use live team data for this exercise.

## One real question and 100 routine updates

Second disposable Northwind demo, same product code and viewport. I opened the conversation for “Decide when the card is taken” with two messages. Builder had asked when to collect the card. I typed a reply without sending. Using the local action API and the two demo agent identities, I alternated Builder and Growth posting numbered “Trial totals unchanged” messages, first 10 then 90 more. The server returned 12 then 102 messages. No new question was added.

| Check | Observed in the running UI |
| --- | --- |
| Is the original answer reachable without a hunt? | The initial browser snapshot placed the top of “Test both” 584 CSS pixels below the viewport top. After 10 posts it was 272 pixels above it. After 100 it was 7,975 pixels above it. |
| Is the right person asking? | The original question still named Builder. The sidebar said “Growth asks” after 100, “Builder asks” after 101, then “Growth asks” after 102. Only the speaker of routine updates changed. |
| Can I resume from “Waiting for you”? | Four requests remained. The question moved to the top and looked recent. Selecting it returned to the thread bottom with the answer still 7,975 pixels above the viewport. |
| Can I finish a thought? | Reply kept keyboard focus and the typed text through the 100 updates. On returning via You, the reply field was empty. This checks the visible draft, not whether a copy exists elsewhere. |
| Can I read in peace? | After 102 posts I scrolled to the question. The button was visible at 649 pixels. One further routine message moved the conversation from scroll offset 0 to 8,881, hiding the answer. |

**Implication.** A correct badge count is insufficient. Test whether a person can reach the exact unresolved question, see who asked it and finish answering without being displaced. If reading at the end, following new activity can still be useful. The key distinction is what the person is doing.

This was scripted traffic through the running product with two synthetic senders, not independent model work. No measured human speedup, long-history benchmark, actual agent steering or release regression claim. Pixel positions illustrate displacement in one viewport, not a proposed pixel budget.

## What the research changes

### 1. Leaving and returning are part of the job

In a controlled task, people who had a chance to prepare before interruption resumed faster. That supports measuring resumption. It does not establish that preserving a scroll offset is enough, or that we should add a warning before every switch. [Trafton et al., 2003](https://www.sciencedirect.com/science/article/pii/S1071581903000235)

**Test.** Interrupt a person drafting a pricing explanation with the card question. On return, can they say which claim they were about to check and continue in the right place? Count rereads and abandoned edits, even if switching took milliseconds.

### 2. Quiet and informed are different outcomes

A randomized field study of 237 smartphone users found benefits in self-reported attention and control with predictable batches. Phones and work sessions differ. It cannot tell us a correct cadence for agent work. [Fitz et al., 2019](https://www.sciencedirect.com/science/article/pii/S0747563219302596)

**Test.** Mix a recovered failure, repeated retries that are still consuming time, a customer deadline and one decision blocking four agents. Can someone ignore the recovered failure, spot the loop and choose between deadline and blockage? If everything is quiet while the deadline slips, the design failed. A person following a live incident may reasonably want every update.

### 3. Recognition beats reconstructing a conversation

[Nielsen's usability heuristics](https://media.nngroup.com/media/articles/attachments/Heuristic_Summary1_A4_compressed.pdf) emphasize visible state, recognition, control and recovery. [Microsoft's human-AI guidelines](https://www.microsoft.com/en-us/research/wp-content/uploads/2020/01/HAI_Guidelines_AAAI_Tutorial_2020_distribution.pdf) add correction and feedback when behavior changes. These are inspection tools, not evidence that a particular screen wins.

**Test.** Ask someone who remembers “Test both” to find the choice, who made it, why and whether it still applies. Repeat with ten old drafts and one later reversal. Fail if the old answer looks current, even if search was instant. Check whether the person had to manually file the answer for a teammate to recover it.

### 4. Fluent explanations can make mistakes harder to catch

In a 199-person experiment, some interventions that slowed acceptance of AI advice reduced overreliance while receiving worse subjective ratings. An explanation alone did not guarantee correct judgment. This does not justify a mandatory confirmation dialog. [Buçinca et al., 2021](https://arxiv.org/abs/2102.09692)

**Test.** Pair a polished “email sent” claim with a test result for the wrong email revision. Can a reviewer catch the discrepancy, ask for correction and verify the next round without rereading unchanged material? Compare false acceptance and missed contradictions alongside speed.

### 5. Monitoring many agents and steering them are separate skills

[ParallelPilot, 2026](https://arxiv.org/abs/2609.33113), a preprint with a 16-person short-task comparison, reports lower tracking effort and higher throughput without a significant improvement in how much control participants felt they had or how successfully they felt they could redirect agents. Small coding studies cannot establish effects for a founder managing support, pricing and product work.

**Test.** Halfway through parallel work, change “collect the card up front” to “test both”. Can the person identify affected work, redirect it once and tell which agents actually adopted the change? Count obsolete outputs, unrelated work interrupted and instructions repeated.

### 6. Make work usable by the next agent

[Anthropic's long-running agent report](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents) describes carrying progress and checks between sessions. [OpenAI's harness engineering report](https://openai.com/index/harness-engineering/) emphasizes discoverable project knowledge and feedback. These are practitioner accounts from vendors, not controlled comparisons. They motivate checking whether the next agent can work independently. They do not prove more generated documentation helps.

**Test.** A fresh agent takes over after a failed attempt. It should identify the goal, the last verified result, the unresolved uncertainty and the next useful step. Give it a superseded answer too. Count repeated investigations, context the person had to paste, unnecessary asks and silent reliance on stale evidence. Include one genuinely missing preference where asking is correct.

### 7. Measure time saved across the whole job

[METR's 2026 update](https://metr.org/blog/2026-02-24-uplift-update/) explains why selection effects and concurrent work complicate estimates of developer speed. A universal AI productivity multiplier would be unjustified.

**Test.** Record active human time, elapsed time to usable result, agent waiting time, corrections and abandoned tasks separately. Include setup and cleanup. A quick approval followed by 30 minutes repairing an error is slower than a careful two-minute review.

### 8. Rare mistakes and long queues deserve different tests

[Wolfe, Horowitz and Kenner](https://www.nature.com/articles/435439a) found rare targets were easier to miss in a visual search experiment. That is a reason to test rare bad approvals, not proof that code reviewers behave identically. A [2025 systematic review of medical decision fatigue](https://pubmed.ncbi.nlm.nih.gov/40591577/) found mixed evidence. Its setting differs from ours. Do not assume that judgment collapses after a fixed number of decisions.

**Two tests.** First, vary where a single wrong revision appears in a run of otherwise correct results. Measure false approvals and unjustified rejections, including a run with no error. Second, compare small and large queues with genuine competing choices. Can people identify what expires first, what blocks others, what can wait and what they deliberately set aside? Keep difficulty comparable and rotate the order. Choosing to defer a low-value decision can be correct.

## A fair comparison

Use the current app first. Give participants equivalent unfamiliar tasks in different orders. Vary update count with agent count fixed, then agent count with update count fixed. Include a joint stress case. Keep consequential facts, uncertainty and difficulty matched. Run a second set with genuinely more decisions. Check novices and repeat users separately. Let people choose their own priorities and ask why afterward. Use observed behavior alongside self-reported effort. No production tracking required.

A tenfold increase in background activity should add no required reading or decisions. Compare median time and the slowest cases, wrong actions, missed obligations, successful deferrals and time to resume. Establish normal variation with repeated baseline trials before choosing any numerical margin. Include a zero-ask case, a deliberately ambiguous case and a real overload case. A user who correctly delegates or declines work can succeed without clearing a queue.


**For a hobby project.** Start with one maintainer repeating the same seeded tasks. Record which actions were necessary, where the person got stuck and what they missed. A scripted replay can catch an extra required step or an unreachable answer. Its elapsed time cannot stand in for human comprehension. Use a paired trial with teammates before claiming an improvement.
