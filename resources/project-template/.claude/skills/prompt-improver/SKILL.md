---
name: prompt-improver
description: This skill enriches vague prompts with targeted research and clarification before execution. Should be used when a prompt is determined to be vague and requires systematic research, question generation, and execution guidance.
---

# Prompt Improver Skill

## Purpose

Transform vague, ambiguous prompts into actionable, well-defined requests through systematic research and targeted clarification.

## When to Use

- Prompt is vague (missing specifics, context, or clear target)
- Prompt lacks sufficient context even with conversation history
- Building or testing prompt evaluation systems

## Core Workflow

### Phase 1: Research

1. Check conversation history first — avoid redundant exploration
2. Review codebase if needed (architecture, patterns, recent changes)
3. Gather additional context (docs, web search for best practices)
4. Document findings to ground questions in actual project context

**Critical Rule:** NEVER skip research. Questions must be grounded in actual findings, not assumptions.

### Phase 2: Generate Targeted Questions

Based on research findings, formulate 1-6 questions:
- **1-2 questions**: Simple ambiguity (which file? which approach?)
- **3-4 questions**: Moderate complexity
- **5-6 questions**: Complex scenarios with multiple decision points

Each question must:
- Be grounded in research findings
- Provide 2-4 concrete options per question
- Address one decision point
- Include brief trade-off explanations

### Phase 3: Get Clarification

Present questions to user using AskUserQuestion tool with clear options.

### Phase 4: Execute with Context

Proceed with the original request using:
- Original prompt intent
- User's clarification answers
- Research findings and context
- Conversation history

## Key Principles

1. **Research First** — always gather context before formulating questions
2. **Ground Questions** — use research findings, not assumptions
3. **Be Specific** — provide concrete options from actual codebase/context
4. **Stay Focused** — max 1-6 questions per prompt
5. **Systematic** — follow the 4-phase workflow

## Example

**Vague prompt:** "fix the bug"

**Research finds:** auth.py:145 has try/catch swallowing errors, tests failing in test_auth.py

**Question:** Which bug?
- Login authentication failure (auth.py:145)
- Session timeout issues (session.py:89)

**User picks:** Login authentication failure

**Execution:** Fix error handling in auth.py:145
