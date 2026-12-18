---
name: correction-to-check
description: Turn a correction from the user into a proposed lint rule or test, so that the same mistake cannot come back. Use when the user says that you did something wrong, asks you to stop doing something, or states a rule for the project ("never use X", "always do Y", "we don't do it that way here").
---

# Correction to check

A rule that only lives in a prompt file (`AGENTS.md`, `CLAUDE.md`) is a request. The model can forget it, and the file grows. A rule that a tool checks fails the build every time it is broken. When the user corrects you, propose a check. Write the check only when the user agrees.

## Steps

1. **Fix the mistake first.** Do what the user asked. Then continue with the steps below in the same reply.
2. **Say the rule in one sentence.** Write the rule as the user means it, for example "Do not call `datetime.now()` without a time zone". If you are not sure what the rule is, ask one question.
3. **Find a check that can catch it.** Look at the tools that the project already uses before you add a new one. Read the configuration (`pyproject.toml`, `ruff.toml`, `Cargo.toml`, `clippy.toml`, `.eslintrc*`, `eslint.config.*`, CI files) and the tests. In order of preference:
   - a rule that the linter already has, and only needs to be turned on (for example a Ruff rule code, a Clippy lint, an ESLint rule);
   - a ban list of the linter (for example Ruff `flake8-tidy-imports.banned-api`, Clippy `disallowed-methods` in `clippy.toml`, ESLint `no-restricted-imports` or `no-restricted-syntax`);
   - a type check (a stricter type, a `Protocol`, a newtype);
   - a test: a unit test for a behavior, or a repository policy test that reads the files (for example a test that fails when a file imports a forbidden module, or when a file is larger than a limit).
4. **Propose it, do not write it.** Show the user:
   - the rule in one sentence;
   - the exact change: the configuration lines or the test code, and the file that gets them;
   - what the check finds in the code now (run the linter or the test in a dry form if you can, and say what you ran; if you did not run it, say so);
   - what the check cannot catch.
   Then ask: "Should I add this check?" Stop and wait for the answer.
5. **Write it only after a yes.** Add the check, run it, and show that it passes (or fix the places that it finds, if the user asked for that). Report only what you ran.
6. **If no check is possible**, say why in one sentence. You can then propose one short line for `AGENTS.md`, and add it only after a yes.

## Do not

- Do not edit `AGENTS.md`, `CLAUDE.md` or other prompt files on your own. Propose the change and wait for a yes.
- Do not add a new tool or dependency when a tool that the project already has can do the check.
- Do not turn on a broad rule set to catch one mistake. Turn on the one rule.
- Do not hide existing violations with ignore comments to make a new check pass. Show them to the user.
