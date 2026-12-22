# mermaid

A Mermaid source as text, for what `graph` cannot say: sequence, class, state, ER and Gantt diagrams.

## Example

```text
sequenceDiagram
  participant U as User
  participant H as Host
  U->>H: prompt
  H-->>U: answer
```

## Rules

- For boxes and arrows, use the format graph.
- Do not write a theme, a colour or an init directive. Kubiq sets them.
- Put a label with special characters in double quotes.
- Keep it to about 14 elements.
