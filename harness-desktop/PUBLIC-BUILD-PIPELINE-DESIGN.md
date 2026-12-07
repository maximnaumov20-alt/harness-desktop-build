# Public Build and Release Pipeline Design

Status: design only. This file is not an executable workflow and does not publish anything.

## Target architecture

- Private repository: `maximnaumov20-alt/harness-desktop`. It remains the sole home for Rust, TypeScript, build scripts, tests, and internal development history.
- Separate public repository: `harness-desktop-public` (name is provisional). It contains the product page, user documentation, issue/discussion entry points, release notes, and signed installer assets only.
- The public repository must never receive source archives, source maps, debug symbols containing paths, build logs with secrets, or source-code artifacts.
- A public workflow may check out the private repository at one exact, reviewed commit SHA, build on a standard GitHub-hosted Windows runner, and publish only installer files plus checksums to the public repository's Releases.

## Required credentials and permissions

1. Add a fine-grained GitHub token as a secret in the public repository, for example `PRIVATE_SOURCE_READ_TOKEN`.
   - Resource owner: the private source repository owner.
   - Repository access: only `harness-desktop`.
   - Permission: Contents: Read-only.
   - No workflow, administration, issues, pull-request, or write permissions.
   - Prefer a GitHub App installation token with the same narrow repository/content read access if that can be operated reliably.
2. The publishing workflow uses the public repository's automatically generated `GITHUB_TOKEN`, with `contents: write` only in a dedicated publishing job.
3. Never put the private-source token in a job that executes code from a public pull request, issue, discussion, fork, or unreviewed branch.
4. Do not use `pull_request_target` to check out or execute contributor-controlled code with secrets or write permissions.
5. Do not print tokens, authorization headers, credential-bearing URLs, or full environment dumps.

## Safe trigger and source selection

- Initially permit only manual `workflow_dispatch` by trusted maintainers.
- Require an explicit full 40-character source commit SHA as an input. Reject branch names, tags, abbreviated SHAs, and values that are not present in the private source repository.
- Display the selected SHA in the run summary and attach it to release provenance.
- A later release-tag trigger may be added only after the tag is protected and its target commit is validated against the approved release process.
- Do not build arbitrary public PR heads. Do not accept a source ref supplied by an untrusted caller.

## Job separation

### Build job
- Runs on a standard GitHub-hosted Windows runner.
- Uses only read permissions in the public repository.
- Checks out the private source using the read-only source token and the validated immutable SHA.
- Pins third-party GitHub Actions to reviewed full commit SHAs.
- Installs locked dependencies and runs the project's required tests before building.
- Does not receive a public-release write token.
- Produces only the expected MSI and NSIS installers. Verify exact paths, file types, non-zero sizes, and reasonable upper size limits.
- Uploads installers as a short-retention workflow artifact. Do not upload the checkout, source tree, intermediate build directories, caches, logs, or debug files.

### Publish job
- Depends on a successful build job.
- Runs in the public repository and downloads only the named installer artifact.
- Has `contents: write` and no private-source token.
- Revalidates the artifact manifest and computes SHA-256 checksums.
- Creates a draft release first; verifies the uploaded assets and checksums; then publishes the release.
- Records the private source commit SHA and build run URL in release notes or provenance.
- Never uploads source archives or build artifacts other than the approved installers and checksum/provenance files.

## Supply-chain and release protections

- Protect the public release workflow and its environment with required reviewers where available.
- Protect release tags and restrict who can publish releases.
- Pin actions to full commit SHAs and review updates.
- Use `npm ci`, Cargo's `--locked`, and the project's existing test/lint checks.
- Do not run untrusted install scripts or third-party binaries without review.
- Keep build and publish jobs separate so build scripts cannot access the release-write token.
- Generate SHA-256 checksums. For production distribution, add Authenticode signing and verify the signature and publisher identity in the updater; a checksum alone proves integrity against accidental corruption, not publisher identity.
- Retain minimal logs. Never log user data, model prompts, credentials, or local paths.
- Test the workflow with a non-production prerelease before publishing a stable release.

## Runner cost and limits

A public repository's standard GitHub-hosted runner usage is generally free under GitHub's public-repository policy, but this is not an unlimited service guarantee. Concurrency, storage, artifact retention, API limits, larger runners, and policy changes can still impose limits. A workflow executing in the private source repository is billed under private-repository plan allowances. The public-workflow/private-source-checkout design can use public-repository runner treatment, subject to current GitHub policy and account limits.

## Existing workflow review and branch changes

The earlier version of `.github/workflows/auto-release.yml` used `pull_request_target` and ran build scripts in a job with release-write permission. That version has been replaced on the `fix/oauth-device-flow-polling-audit-docs` branch (PR #10) with a `push` to `main` trigger. The workflow now separates a read-only Windows build job from a publishing job that receives `contents: write` but does not check out or execute source code. Only installer packages are passed between jobs; the publish job validates file types and sizes and generates SHA-256 checksums. The artifact upload/download actions are pinned to full commit SHAs.

This is a proposed change in an unmerged PR, not an active change on `main`. It still requires successful CI, workflow review, and a controlled release test. The private-source token described above is for the future separate public-repository architecture; do not add it to this current-repository workflow.

## Prerequisites before implementation

- Create the separate public repository manually in GitHub; the currently connected GitHub actions do not expose a confirmed repository-creation operation.
- Keep the source repository private and verify its visibility after setup.
- Finalize the license and public product-page wording. The current licensing policy is a draft, not a grant of rights.
- Configure protected branches/tags and required CI checks.
- Add the narrowly scoped private-source read credential to the public repository's Actions secrets.
- Decide whether stable releases require Authenticode signing and establish the publisher certificate.
- Implement and test the workflow in the public repository. This design document is deliberately not placed in `.github/workflows` and cannot run accidentally.
