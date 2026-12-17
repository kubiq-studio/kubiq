---
id: inbox-feedback-tools
title: The AskUserQuestion tool schema
kind: proposal
status: proposal
summary: A raw capture of the AskUserQuestion tool input schema and its constraints, kept as reference material for the feedback tools.
read_when: you are designing a question or feedback tool for a harness
updated: 2026-12-17
---
The `AskUserQuestion` tool takes a `questions` array and two optional fields.

| Field | Type | Meaning |
|---|---|---|
| `questions[].question` | string | The complete question. It ends with `?`. |
| `questions[].header` | string | A short label, 12 characters at most, shown as a chip. |
| `questions[].options[].label` | string | The display text, 1 to 5 words. |
| `questions[].options[].description` | string | What the option means. |
| `questions[].options[].preview` | string, optional | Preview content such as a code snippet or a mockup. |
| `questions[].multiSelect` | boolean | `true` allows many selections. `false` allows one. |
| `annotations` | record, optional | For each question, the free-text `notes` the user added and the `preview` of the selected option. |
| `metadata.source` | string, optional | An identifier for tracking, for example `remember`. |

Constraints:

- A call holds 1 to 4 questions.
- Each question holds 2 to 4 options.
- A header holds 12 characters at most.
- A label holds 1 to 5 words.
- Only single-select questions support previews.
- The user can always select "Other" and type free text.
