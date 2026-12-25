# How a recipe is written

A recipe teaches one kind of space by the showcase that solves it. An agent reads it, copies the
decisions, and changes the subject. Each recipe has these parts, in this order, in 80 to 170 lines:

1. **What it is**: two sentences, the tool it copies, and when to start from it. A line that names
   the example with the complete source, `examples/<name>/`.
2. **Screen**: a small text sketch of the regions with sizes, and which surface each one is.
3. **Decisions**: what was chosen and why, and what was tried and dropped.
4. **Files**: what each file holds, and the order to write them in.
5. **Build it**: numbered steps. Each step has the smallest code that shows its one idea. Not a copy of
   the source.
6. **Traps**: what went wrong while it was made, and the fix.
7. **Check it**: the clicks that prove it works, and what to look for on the screen.
8. **Change the subject**: two or three other spaces that this one turns into, and what to replace.

Rules for the code: a block marked `check` must pass the type checker as a module of its own, with its
imports. A block marked `run=<space>/<path>` belongs to a complete space that must run. Use `check`
wherever a block can stand alone. Leave the mark out only for a fragment.
