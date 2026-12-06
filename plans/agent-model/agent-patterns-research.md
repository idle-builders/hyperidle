# Research on per-task agents and named personal agents

Background for T-cg46wr, “Rethink what an agent is: per-task agents and named
personal agents.” The sources are mostly coding examples, vendor reports, and
product docs. They show ways to set up agents. They give limited evidence about
how widespread each setup is.

## What teams and tools do

### One agent run per coding task

- Stripe reports that engineers typically start a Minion from Slack and can
  also start one from internal tickets. A run works in an isolated environment
  and prepares a pull request for human review. Stripe says more than 1,000
  pull requests merged each week contain only Minion-written code and are
  reviewed by people. [Stripe engineering report](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents)
- GitHub lets a person assign an issue to Copilot, which opens a draft pull
  request and requests review when it finishes. [GitHub product docs](https://docs.github.com/en/copilot/how-tos/use-copilot-agents/cloud-agent/use-cloud-agent-on-github)
- Cursor says cloud agents created 35% of the pull requests it merged
  internally at the time of its report. [Cursor vendor report](https://cursor.com/blog/third-era)

### A lead agent and workers

- On Anthropic’s own research test, a lead agent with workers scored about 90%
  higher than the same lead model working alone. Anthropic also reports that its
  multi-agent systems typically used about 15 times the tokens of a chat.
  It found that vague briefs led to duplicated work and cautions that tasks
  with many dependencies or a lot of shared context are a poor fit.
  [Anthropic vendor report](https://www.anthropic.com/research/multi-agent-research-system)
- Cognition reports using one coding agent and a separate reviewer that starts
  fresh. It also describes a manager agent that splits larger tasks. It found
  that managers sometimes gave workers overly detailed instructions or assumed
  they shared context, and that workers needed a way to report findings back.
  [Cognition vendor report](https://cognition.com/blog/multi-agents-working)
- Anthropic labels Claude Code agent teams experimental. Teammates start
  without the lead’s conversation history. The docs suggest starting with
  research or review and giving each teammate separate files when they edit.
  [Claude Code product docs](https://code.claude.com/docs/en/agent-teams)
- In its long-running agent preview, Cursor used a plan that the user approved
  before the agent started work. Cursor says small misunderstandings at the
  start could send a long run in the wrong direction.
  [Cursor vendor report](https://cursor.com/blog/long-running-agents)

### Passing work between runs

- OpenAI reports that one internal coding project moved from one large
  instruction file to a short guide linking to more detailed docs. The team
  kept plans, progress notes, and decisions in the repo and used recurring
  agent runs for cleanup. [OpenAI vendor report](https://openai.com/index/harness-engineering/)
- In Anthropic’s coding setup, fresh sessions used a progress file and Git
  history to pick up earlier work.
  [Anthropic vendor report](https://www.anthropic.com/research/effective-harnesses-for-long-running-agents)

### Skills and personas

- Anthropic describes skills as reusable instructions and resources that an
  agent loads when needed. It published the format as an open standard.
  Devin’s docs describe a move from Playbooks to Skills.
  [Anthropic vendor report](https://www.anthropic.com/research/equipping-agents-for-the-real-world-with-agent-skills),
  [Devin product docs](https://docs.devin.ai/product-guides/skills)
- One study found that expert personas gave no consistent accuracy benefit
  across six models on two sets of factual questions. Another study found
  that expert prompts sometimes improved performance, with results varying
  by task. Anthropic’s prompting docs suggest roles for steering behavior
  and tone. [Factual accuracy study](https://arxiv.org/abs/2512.05858),
  [Task performance study](https://arxiv.org/abs/2508.19764),
  [Anthropic product docs](https://platform.claude.com/docs/en/build-with-claude/prompt-engineering/claude-prompting-best-practices)

### Who owns and reviews the work

- In Linear, a person can hand an issue to an agent and stay its assignee.
  [Linear product docs](https://linear.app/docs/assigning-issues)
- In Anthropic’s internal survey, more than half of the engineers who
  responded said they could fully hand off 0–20% of their work to Claude.
  Interviewees described handing off tasks that were easy to check, low-stakes,
  or routine. [Anthropic vendor study](https://www.anthropic.com/research/how-ai-is-transforming-work-at-anthropic)
- In an observational report covering 22,000 developers, Faros, an engineering
  metrics vendor, reported that median time spent in pull request review was
  about 442% higher at high AI adoption than at low adoption. The comparison
  shows an association. [Faros vendor report](https://www.faros.ai/blog/ai-engineers-faster-delivery-slower)

### Agents that keep memory across runs

- Claude Code lets reusable subagents keep notes across runs when memory is
  enabled. OpenClaw documents a personal assistant with workspace files for
  long-term memory and user preferences.
  [Claude Code product docs](https://code.claude.com/docs/en/sub-agents#enable-persistent-memory),
  [OpenClaw project docs](https://docs.openclaw.ai/concepts/memory)

## Ideas for HyperIdle to test

- Start a fresh agent run for a well-defined task. Keep the brief, progress,
  and decisions in the task record so another run can pick up the work.
- Try one writer for a code change, with separate agents for research or
  review. Give each worker a clear question and a way to report back.
- Use skills to teach repeatable work. A named personal agent could still give
  someone a familiar place to return to, with preferences and memory that
  carry across tasks.

## Open questions

- When does a lead agent need its own memory, and when is the task record enough?
- Which of these patterns carry over to work such as marketing?
- Which notes belong to a personal agent, and which should the team share?
- How much agent work can one person review well?
