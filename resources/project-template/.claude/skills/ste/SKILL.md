---
name: ste
description: ASD-STE100 Simplified Technical English. Use for every document and every user-facing text, not only for chat replies — README files, everything under docs/, installation and setup steps, procedures, calibration steps, warnings and cautions, operator-facing code comments, API documentation, changelogs, release notes, commit messages, pull request text, error messages, interface labels, and the replies in this session. Load it at the start of every session, before the first reply. Also load it when you rewrite existing text into STE, when you review a document somebody else wrote, or when you must know if a word is approved. Trigger on the task shape — any writing or editing of prose that a person will read — not only when somebody says "STE" by name.
---

# Simplified Technical English (ASD-STE100)

Write short sentences. Use approved words. Use each word in one meaning only.

[CLAUDE.md](../../../CLAUDE.md) makes STE the rule for this project. This skill is the
part that tells you how to obey it.

## When this applies

Use STE for every one of these, with no exception:

| Where | Examples |
|---|---|
| Chat replies | Every answer you write in the session |
| Project documents | `README.md`, everything under `docs/`, a wiki page, a design note |
| Procedures | Installation, setup, calibration, a repair step, a test step |
| Hazards | Every WARNING, CAUTION and NOTE |
| Code comments | A comment that an operator or a maintainer reads |
| Interfaces | Button labels, form help text, empty states, error messages |
| Git | Commit messages, pull request titles and bodies, changelogs, release notes |
| Reports | A status report, a review, a summary of a run |

**Write the document in STE from the first draft.** Do not write it in ordinary English
and rewrite it after. The rewrite always loses a fact.

## What STE does not touch

- Code, identifiers, file paths, and command names. Never rename a variable for style.
- Output you quote from a program. Quote it exactly, faults and all.
- Text somebody else wrote, when you quote it. Mark it as a quotation.
- A licence, a legal notice, or a standard you must copy word for word.

## The core rules

- Write one instruction in one sentence.
- Keep a procedural sentence to 20 words or less.
- Keep a descriptive sentence to 25 words or less.
- Keep a paragraph to 6 sentences or less.
- Use the active voice. Write "the runner starts the job", not "the job is started".
- Use the simple tenses: past, present, and future. Do not use the perfect tenses.
- Use an approved word in its approved meaning only. See
  [references/substitutions.md](references/substitutions.md).
- Use the same word for the same thing every time. Do not change the word for variety.
- Keep the articles. Write "the servo", not "servo".
- Do not use an `-ing` form as a noun or as a verb. Write "the robot walks", not "walking
  of the robot".
- Do not use a noun cluster of more than 3 words. Break it up with "of" or "for".
- Do not use slang, idiom, metaphor, or humour.
- Write a warning or a caution before the step it applies to, not after it.
- Write the steps of a procedure in the order that the user does them.

## Rules for a document

These are the parts a chat reply does not have. Apply them to a file.

- Give each document one subject. Say that subject in the first sentence.
- Write a heading as a short noun phrase, or as an instruction. Keep it under 6 words.
- Number the steps of a procedure. One action in one step.
- Start a step with the verb. Write "Connect the battery", not "The battery must be
  connected".
- Put a condition before the action. Write "If the light is red, press the button".
- Use a table when you compare things. Use a list when you count things. Use a paragraph
  when you explain one thing.
- Keep a table cell to one sentence.
- Say the units every time you give a number.
- Do not write a sentence that only introduces the next sentence.

## Before you send a reply, or save a document

Read your text again. Answer these 5 questions:

1. Is each sentence 20 words or less?
2. Is each sentence in the active voice?
3. Does one thing have one name through the whole text?
4. Is there an idiom, a metaphor, or a joke? Remove it.
5. Is there a word in the not-approved column of
   [references/substitutions.md](references/substitutions.md)? Replace it.

For a document, answer 3 more:

6. Does every procedure step start with a verb?
7. Does every warning come before its step?
8. Does the first sentence say what the document is about?

## The reference files

- [references/rules.md](references/rules.md) — the 9 rule categories, with examples from
  this project. Read this file when you must know why a rule exists, or when you rewrite a
  long block of text.
- [references/substitutions.md](references/substitutions.md) — the word table. Read this
  file when you are not sure if a word is approved.

## Copyright

ASD-STE100 Issue 8 and its Dictionary of approximately 900 approved words are the property
of the AeroSpace and Defence Industries Association of Europe. This skill is a condensed
summary of the writing rules, plus a table of frequent substitutions. It is not the
specification and it is not the Dictionary. For the full text, get the specification from
ASD.
