# Repository Guidelines

## Project Structure & Module Organization

This repository is currently a clean workspace. No source code, tests, assets, or
build manifests have been added, and the directory is not yet a Git repository.
As the project is scaffolded, use a predictable layout:

- `src/` for application or library source code
- `tests/` for automated tests that mirror the `src/` structure
- `assets/` for static files such as images and fixtures
- `scripts/` for development and CI helper scripts

Keep generated output such as `dist/`, `build/`, `coverage/`, and dependency
directories out of version control.

## Build, Test, and Development Commands

No build or test tooling is configured yet, so there are no canonical commands.
When adding a package manifest, also add the real commands to this section and to
the project README. Typical commands may include:

```sh
npm install    # Install dependencies
npm run dev    # Start the local development environment
npm test       # Run the automated test suite
npm run build  # Produce production artifacts
```

Treat these as examples only; document the commands that match the chosen stack.

## Coding Style & Naming Conventions

Adopt one formatter and linter when the project is scaffolded, then keep all
committed code formatted. Match the conventions of the first established module.
Use clear, descriptive names for files, functions, and variables. Prefer
`PascalCase` for types and components, `camelCase` for functions and variables,
and lowercase or kebab-case for files unless the selected ecosystem specifies
otherwise. Keep modules focused and avoid committing commented-out code.

## Testing Guidelines

No test framework or coverage target exists yet. Once testing is configured, place
tests under `tests/` or beside the code they cover, and use the framework's
standard naming pattern (for example, `feature.test.ts`). Add regression tests for
bug fixes and run the full suite before opening a pull request.

## Commit & Pull Request Guidelines

There is no commit history to derive conventions from. Use Conventional Commits,
such as `feat: add workspace loader`, `fix: handle empty input`, or
`docs: update setup steps`. Keep commits focused and subjects imperative and
under 72 characters. Pull requests should summarize the change, explain the
rationale, list verification steps, and link related issues. Include screenshots
for user-interface changes.

## Agent-Specific Instructions

Inspect the current manifest and tooling before assuming a stack or command.
Never commit secrets, credentials, or generated artifacts. Update this guide when
the repository structure, commands, or conventions change.
