# Phase 2.5 • Human attention is the scarce resource

**HyperIdle should let a small team get more useful work done as agents produce more information, without making people read, monitor or coordinate proportionally more.** The first measure of speed is how quickly a person can make the right move and get back to their own work. Saving a click that costs ten minutes of checking later is a loss.

Build for founders and small teams. HyperIdle itself must be sustainable as an open-source hobby project. Nobody should have to administer it as a second job. A person should be able to leave for lunch, return to a hundred changes, answer two questions and carry on. When there really are a hundred independent decisions, show that honestly.

[Current app walkthrough, research and counterexamples](evidence.md)

## First principles

1. **The unit of progress is a useful outcome.** More activity, messages or generated work can mean more work for the person. Judge speed over the whole journey, including verification, interruptions and rework.
2. **Human judgment is scarce.** Let agents resolve what they can from the goal, existing decisions and available evidence. Prevent avoidable coordination at the source. Ask when a wrong guess would cost more than an interruption. An agent can choose a variable name. Changing when customers are charged warrants asking if the team has no settled policy.
3. **Attention belongs to the person.** They choose when to focus, supervise, explore or step away. Distinguish being informed from being needed. A person who wants to follow everything should be able to. Everyone else should be able to ignore routine progress. A time-critical exception must still be visible before the opportunity to act expires.
4. **Make important changes easy to understand and verify.** Lead with the outcome, its consequence, what changed and what remains uncertain. Preserve the route to original evidence. Let trust grow from demonstrated results on similar work. An agent’s confidence is not proof. Never make a person choose between reading everything and trusting a summary blindly.
5. **Delegation should free the person from tracking the work.** The team should know who has the next move. A person can leave, redirect or stop work without reconstructing context or starting over.
6. **Make learning compound.** Obsolete advice should lose prominence without making people maintain a filing system. A decision with its reason and scope should help the next person or agent avoid repeating the investigation. Change a decision when its assumptions change. Private context stays with its intended audience.
7. **People should never be couriers between agents.** When one agent finishes research that another needs, the next agent should get the result, its limits and the original goal. Escalate a genuine disagreement or missing decision once. A person should never need to paste status between chats.
8. **Make overload manageable.** When real decisions multiply, help people compare consequences, urgency and how much work waits. Let them defer, delegate or decline without losing track. A hundred real decisions deserve honest choices about what to leave undone.
9. **Make steering as easy as starting.** A person should be able to change direction once and tell which work actually changed. Acknowledging an instruction and acting on it are different. Surface repeated failure while it is still cheap to intervene.
10. **Make mistakes cheap to correct.** If a person resolves the wrong comment, let them undo it where it happened. When an effect cannot be undone, make its scope clear before acting. Prefer a quick correction over a routine confirmation.
11. **The product must save more effort than it creates.** Count setup, maintenance and recovery. Useful defaults should work for one person on day one. Collaboration should add leverage without creating an administrator's job.

## Three ways the principles can fail

**One question under a hundred updates.** In the [current app test](evidence.md#one-real-question-and-100-routine-updates) the waiting count stayed right, the sidebar said “Growth asks” while Builder’s question was still open, and one incoming message pulled the answer out of view. Progress belongs to the thread. The question belongs to its asker. Where I am reading belongs to me. Judge all three separately.

**Fifty good results followed by one bad one.** Scrutiny should fit the consequence of a mistake. Let a cheap, reversible edit proceed and keep correction close. For a pricing decision, surface the assumption, exact change and evidence that could contradict it. A string of successes does not prove this result. Do not make every small edit pay the cost of reviewing a billing change.

**Three agents agree because they copied one guess.** Growth assumes every trial has a card. Builder changes checkout. Support drafts an email. Three consistent outputs still rest on one unchecked premise. A useful handoff carries that uncertainty forward. If the premise falls, a person can see which results depend on it, change course once and verify what recovered. Unrelated work continues.

## What those principles should feel like

These are examples for discussion. They do not approve features or prescribe a screen.

| Everyday situation | Example test |
| --- | --- |
| **Lead with what needs me.** | On return, separate requests for my judgment from progress, things waiting on others and finished work. Say who needs what, what is blocked and what happens next. I can tell when nothing needs me. A deferred request returns when relevant. Reading it never counts as answering. |
| **Group by outcome.** | One task generates 40 tool calls, five retries and a result. Show one outcome with its current owner and status. Let me inspect the attempts. Two unrelated asks on that same thread remain two distinct asks. |
| **Show the difference since I left.** | Round two opens on the changed paragraph, the reason and unresolved comments. Preserve the previous version for comparison. A renamed file should not make me reread an entire review. |
| **Make the short version trustworthy.** | From a claim like “checks passed” open the exact result for this revision. Distinguish observed facts, agent judgment and unknowns. A later edit cannot inherit the old proof. Understanding routine changes should require no extra setup or long wait. |
| **Let me act where the evidence is.** | Answer, redirect, stop or give a verdict beside the relevant work. Show its scope before acting. A review on a task part should never look like approval of the whole project. An answer returns to the right agent without copy-paste. |
| **Delegate once and get out of the way.** | From a message, document selection or review pin, give a goal to an installed agent. Carry the source and relevant context along. No mandatory task form, named-agent setup, supervision of every step or routine confirmations. Keep steering, hold and stop easy to reach. When an agent does need help, give the choice, recommendation, tradeoff and cost of waiting. Let unrelated work continue. |
| **Protect uninterrupted work.** | Incoming updates do not reorder a target under the pointer, move the caret, steal focus or force a scroll. Group routine notifications. Opening the same request through another route clears duplicate unread badges, never the obligation itself. |
| **Make leaving cheap.** | Close the local window while agents work. Return to the same draft, selection and reading position when still valid. Back from a review returns to the exact task part. No need to reconstruct the next step from a transcript. |
| **Make the second time faster.** | Find a prior decision by its words, source or object. Switch from Find to Ask without retyping. Turn a useful answer into shared knowledge with its origin. The next run can reuse the current decision and see what it superseded. |
| **Reward fluency without requiring expertise.** | First start gets a person to useful work with one installed program. A missing login has one clear remedy. Frequent paths work from the keyboard, with a pointer and through accessible controls. Typing and navigation stay responsive on a busy workspace. |
| **Recover without detective work.** | After a lost reply show whether work was accepted, refused or remains uncertain. Reconcile before repeating it. Keep authorized conflicting edits available. Explain the next safe action in the user's terms, with diagnostics available separately. |

## What this asks of maintainers

- **Trust people and agents.** Let teams change their practices themselves. Add a narrow checkpoint only by choice or to solve an observed problem.
- **Keep ownership affordable.** Minimize what the team must keep working over time, including code we write ourselves. User experience wins a tradeoff. A smaller dependency count alone never justifies a rewrite.
- **Make the next change obvious.** A fresh agent or contributor can find a rule, change it and prove it from the repository alone. Keep one home per rule. Verify the real experience.
- **Make speed last.** Test normal use with years of history and bursts of activity. More past work should not slow today's typing, navigation or decisions.

## How we choose

**User experience comes first by a wide margin.** Compare time to a correct outcome, attention consumed and ease of recovery. If equal, choose the smaller lifetime maintenance burden. Technology preference comes last. Losing work, exposing a private conversation or silently acting twice are incorrect outcomes. Solve those failures at their source instead of putting a permission prompt in front of every action.

## The absence test

Give a person the same two decisions in two realistic workspaces. In one, a single agent made ten updates. In the other, ten agents made a hundred. Include a superseded review, a failed attempt that recovered and a completed result worth finding later. Ask the person to locate both decisions, explain their consequences, inspect the changed evidence, answer one, deliberately defer the other and resume a draft.

Pass only if both decisions stay visible until handled, no obsolete request looks current, no extra interruption or required drill-down comes from routine activity, and answers reach the intended sessions. Time to first correct action and time away from the draft should stay within normal variation for the same task. Measure that variation before setting a percentage. Use matched tasks, swap the order between participants and count unrelated items opened. If both versions are slow, both need work. Repeat with no pending decisions and with many genuinely independent asks. With no asks, verify the person can confidently leave. Under overload, verify they can identify consequences and recover deferred work. Never optimize a count by hiding work. This is a proposed test, not a measured result.


## Standing founder preference, separate from the principles

Aim toward zero dependencies after user experience and lifetime maintenance cost. Each should see substantial use and offer something genuinely hard to maintain ourselves. If neither buying nor building meets the experience and maintenance goals, make that conflict explicit. Writing our own framework remains an option for later discussion. No technology choice follows from this draft.
