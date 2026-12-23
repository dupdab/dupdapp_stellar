# Contributing

Thanks for contributing to dupdapp_stellar. This guide covers the basics for
getting a change merged.

## Workflow

1. Create a branch from `main`.
2. Make your change and keep the commits focused.
3. Open a pull request using the template in `.github/PULL_REQUEST_TEMPLATE.md`.
   Link the issue it closes.
4. Make sure CI passes and address review comments.

## Branch protection

`main` is protected. Direct pushes and force pushes are not allowed, and merges
require approval plus passing CI checks. History stays linear, so use squash or
rebase merges. The full policy, required checks, and open items are in
[docs/branch-protection.md](docs/branch-protection.md).

## Deployments

Mainnet deploys are gated by the `mainnet` environment and release tags. See
[docs/deployment.md](docs/deployment.md) before touching release or deploy
workflows.
