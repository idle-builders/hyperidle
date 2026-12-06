# How teams actually use AI agents (late 2025 – Dec 2026)

## (a) Bottom line
1. Most common setup: a fresh agent per task, started from a ticket or chat. It works in a sandbox, ends at a reviewed PR, then is gone.
2. Agents don't hold the memory. Files do: short repo guides, checked-in plans and progress notes, and skills that load on demand.
3. One boss agent with workers works for research and review. Several agents writing the same code at once still mostly fails.
4. Personas don't make answers more accurate. Skills, tool limits and a tight brief replaced them.
5. The real limit is how much people can review, not how many agents you can start.

## (b) Patterns: what works, what doesn't

**One short-lived agent per task (strong evidence)**
- Stripe starts its agents from Slack or tickets. Each runs alone in a sandbox that starts in about 10s and returns a PR that passes CI. Stripe says over 1,000 merged PRs a week are written entirely by agents, and humans review each one. CI gets at most 2 rounds, and rules are scoped by folder. ([Stripe, Feb 9 2026](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents))
- GitHub Copilot: you assign an issue to Copilot "like a human", and it opens a draft PR for your review. ([GitHub docs](https://docs.github.com/copilot/concepts/coding-agent/about-copilot-coding-agent))
- Cursor says cloud agents wrote 35% of its internal merged PRs. It describes the human job as defining problems and reviewing results. Vendor claim. ([Cursor, Feb 26 2026](https://cursor.com/blog/third-era))

**Boss agent plus worker agents (narrow wins)**
- Anthropic's research system beat a single agent by 90% on its own internal test, but used about 15× the tokens of a chat. It fails when agents need shared context. Vague briefs led workers to duplicate each other's work. ([Anthropic, Jun 2025](https://www.anthropic.com/engineering/multi-agent-research-system))
- Cognition (Devin) says several agents writing in parallel still has no real adoption. What works: one writer plus a reviewer that starts with a clean context, and a manager agent that spawns child agents. What fails: children wrongly assume they share the manager's state, findings don't flow back up by default, and managers give orders that are too detailed. ([Cognition, Apr 22 2026](https://cognition.ai/blog/multi-agents-working))
- Claude Code agent teams are still experimental. Teammates don't get the lead's history. The docs advise 3–5 teammates, research and review first, and separate files per agent. ([Claude Code docs](https://code.claude.com/docs/en/agent-teams))
- Cursor's long-running agents ask you to approve a plan first, because early wrong guesses grow. Models still "forget the big picture". ([Cursor, Feb 12 2026](https://cursor.com/blog/long-running-agents))

**Handover lives in files**
- OpenAI built about 1M lines with no hand-written code. One big instruction file failed. A ~100-line "map" pointing to other docs worked, along with plans and decision logs in the repo. Weekly human cleanup "didn't scale", so they now run background cleanup agents. ([OpenAI, Feb 11 2026](https://openai.com/index/harness-engineering/))
- Anthropic: each session starts blank, so a progress file plus git history carries the work forward. ([Anthropic, Nov 2025](https://anthropic.com/engineering/effective-harnesses-for-long-running-agents))

**Skills instead of personas**
- Agent Skills load on demand and became an open standard. ([Anthropic, Oct 2025](https://www.anthropic.com/engineering/equipping-agents-for-the-real-world-with-agent-skills)) Devin is moving its Playbooks to Skills, and new accounts get only Skills from Oct 24 2026. ([Devin docs](https://docs.devin.ai/product-guides/skills))
- Expert personas didn't reliably raise accuracy across 6 models. ([Wharton, Dec 2025](https://arxiv.org/abs/2512.05858)) Another study is more mixed. ([Aug 2025](https://arxiv.org/abs/2508.19764)) Anthropic still says a role sets "behavior and tone". ([docs](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices))

**How people and agents split the work**
- People assign work and stay responsible. In Linear, an agent is only a "delegate" and the person stays the assignee. ([Linear docs](https://linear.app/docs/assigning-issues))
- Most Anthropic engineers say they can *fully* hand off only 0–20% of their work, mostly things easy to check. ([Anthropic, Dec 2 2025](https://www.anthropic.com/research/how-ai-is-transforming-work-at-anthropic))
- Faros tracked 22k developers. Median PR review time rose 441%, PRs merged with no review rose 31%, and bugs per developer rose 54%. Observational data from a metrics vendor. ([Faros, Apr 27 2026](https://www.faros.ai/blog/ai-engineers-faster-delivery-slower))
- Cloud sandboxes for parallel or unattended work, the laptop for close steering. ([Cursor](https://cursor.com/blog/third-era))

## (c) What it means for HyperIdle
- **"Named, configured agents matter less": supported for workers, with a catch.** Workers are disposable. But Claude Code now gives reusable agent *types* their own memory ([docs](https://code.claude.com/docs/en/sub-agents)), and Stripe and Factory still use roles (worker, checker, reviewer). What lasts is a *definition* (skills, tools, model) and the *person who answers for it*, not a persona.
- **"One temporary agent per task": strongly supported.** Add one rule: only one agent writes a given piece of code. Extra agents read or review.
- **"Skills over personas": supported.** A "discipline" maps well to a set of skills, tool limits and a reviewer's point of view.
- **"An orchestrator spawns and steers": partly supported, and the riskiest belief.** It works for spreading out research and review. It is weak at passing context down, getting findings back, and cost. At Stripe and GitHub the orchestrator is often a person or a fixed pipeline (ticket → sandbox → CI → review). HyperIdle's real edge may be the task record and handover notes, not the orchestrator.
- **Counter-evidence:** always-on personal agents with memory, like OpenClaw, became hugely popular in 2026, despite serious security incidents. ([MacStories](https://www.macstories.net/stories/clawdbot-showed-me-what-the-future-of-personal-ai-assistants-looks-like/)) So a long-lived identity still wins for a *personal* agent, which matches the founder's view.

## (d) Open questions
- Does a long-lived orchestrator with memory beat a fresh one that reads a good task record? No hard data.
- Nearly all evidence comes from coding. Spawning a marketing agent on demand is untested in public reports.
- Should memory belong to an agent type or to the workspace? Products disagree.
- How many parallel agents can one person review? Guidance says 3–8, but it's anecdotal.
- Most numbers are vendor claims that haven't been checked independently.
