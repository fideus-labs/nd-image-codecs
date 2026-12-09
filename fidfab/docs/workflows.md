# Workflows

The pipeline in detail, how to run it, and what the steward gates and the history rewrite do.
The [README](../README.md) has the overview: the diagram, and the tables of workflows and
components.

## How it fits together

1. You start a run with a goal (`--goal "…"` or `--goal-file task.md`). Before its work starts, the
   run tries Claude and each wall's tool (CodeRabbit, Codex, Gemini), and stops at a gate when Claude or
   CodeRabbit is down, or when neither Codex nor Gemini answers; Codex alone down is recorded, and
   Gemini reviews in its place. Each check is one short request to its model, which a metered
   account pays for like any other. For `medium` and
   `large`, a Claude Code (fable) session first produces planning documents and pauses at a
   human gate; you approve or type feedback, as many rounds as needed.
2. Claude Code implements the approved plan in the sandbox.
3. The verification pipeline runs over the diff: coverage of uncovered behaviour (opus), a
   [ponytail](https://github.com/DietrichGebert/ponytail) review (fable) that simplifies the
   change, Codex (astra) review, Claude (fable) review, CodeRabbit review and autonomous fix
   (opus), a security review, a personal-data decision with an optional Cloudflare security
   audit, each followed by an opus "verify and address" pass that writes a Markdown record of
   the approach taken per finding. The ponytail review is the `ponytail-review` skill of the
   plugin in the sandbox image; in an image built before the plugin was added, the stage
   records the review as skipped, so rebuild the image. A Codex review that cannot run (a
   usage limit, a login) is done by Gemini instead, and so is every later one of the run once
   Codex is down; only when Gemini fails too does the review stop at a human gate. A
   CodeRabbit review that cannot run stops at a human gate. At either gate, retry once it is
   lifted, or continue without the review (Claude's built-in review stands in for CodeRabbit),
   which the records and the PR description say; continuing holds for every later review of
   the run. A retry at the CodeRabbit gate is free; Gemini's third failure in a run ends the
   run, however many retries worked between. Once Codex is down in a run, a retry of the
   independent review is Gemini's, so it waits for Gemini to recover even if Codex has; a
   new run tries Codex again. The Codex, Claude and CodeRabbit reviews run again while a pass
   still changed the code, five passes at most ([The review loop](#the-review-loop)).
   Any other failed stage
   ends the run unless its component routes the failure (the steward tries again after an hour, a
   failed history rewrite is still verified, the personal-data audit runs when Codex cannot
   decide); `fabro fork` resumes it from a checkpoint, with the secrets as they are now and
   `.fidfab/` as it was then ([Forks](#forks)).
4. opus writes the commit, opens the PR with `gh pr create --fill`, then rewrites the title and
   body from the actual diff and task context.
5. The pull request gets the label `steward-in-progress`, which stays on until the history
   rewrite is over ([The steward-in-progress label](#the-steward-in-progress-label)).
   A steward loop (opus) addresses review threads, rebases on conflicts, fixes failing CI, then
   waits and repeats until the PR is quiet and green. The wait (`fidfab-pr-wait`) ends when a
   review is submitted, the PR gets a merge conflict, or a check suite completes and a check
   has failed or none is left pending, and after three hours at the latest, which is when a
   change without an event (a reviewer resolving a thread, a commit status) is seen. It
   listens with `gh event listen`, GitHub's event streams, a preview: with a `gh` before 2.105,
   an account or token not enabled for them, a host other than `github.com`, or a stream that
   stays down for an hour, the wait is an hour, as it is after a steward stage that failed. The
   stage that waited then reads the pull request's status itself. A pull request without any
   check counts as green only once its head is a minute old: until then CI may not have
   reported yet. By default you screen each round of review comments before an agent reads
   them and approve the replies before they are posted
   ([Review comments are untrusted](#review-comments-are-untrusted)).
6. When the steward leaves the PR green and quiet, opus rewrites the branch's commits (Fabro's
   per-stage checkpoints and the fixes made along the way) into logically related commits with
   meaningful messages, without changing the code, and force-pushes the pull request branch
   ([Commit history](#commit-history)). Then the label comes off, also when the history was
   left as it was.

The models, effort levels, and tools for each step are declared in the DOT graphs under
`.fabro/workflows/` and the components under `components/`; the prompts are plain Markdown
under `components/prompts/`. The review prompt used by both the Codex and Claude review stages
is `components/prompts/partials/review-priorities.md`. The native nodes (the preflight's Gemini
check and the review in place of Codex) pin `vertex-gemini-4-neon`; one without an explicit
model uses the `[run.model]` in each `workflow.toml` (`vertex-gemini-3.8-flash` on the `litellm`
provider).

### Effort levels

Every agent stage sets its effort level explicitly, and `tests/test-effort-levels.sh` checks it
against this table, using the role word in each node's `class` (`implement`, `review`,
`security`, ...) and an `override` table for the nodes whose class does not decide the level:

| Stages | Effort |
|---|---|
| Claude implementation (`small` and `medium` `implement`) | `xhigh` |
| Claude planning (`medium` plan and its revisions; `large` roadmap draft, its revisions and the response to the critique) | `xhigh` |
| Verify and address after the Claude review, the Codex review and the ponytail review | `xhigh` |
| Claude and Codex review (ponytail review, Codex review, Claude review, CodeRabbit and built-in review, security review, personal-data security audit, `large` roadmap critique) | `high` |
| Every other Claude and Codex stage (coverage, verify and address after the other reviews, personal-data decision, commit, pull request, steward, history rewrite) | `medium` |
| Gemini 4 Neon where it reviews in place of Codex (the code, or the `large` roadmap critique) | `high` |
| Every other Gemini stage (the `[run.model]` default, the preflight check) | `medium` |

Claude Code and Codex take the level from `--effort` on the node's `acp.command`; Gemini takes
`reasoning_effort` on the node and `[run.model.controls]` in `workflow.toml`.

### The review loop

The Codex, Claude and CodeRabbit reviews are one stage of the workflow graphs, `review_loop`
(`components/review-loop.fabro`), which can run the three more than once:

- A pass is the three reviews in that order, each with its findings verified and addressed.
- `fidfab-review-loop` records the checksum of the branch diff (`fidfab-diff --full-index`, with
  whole object names, so that objects a fetch or a gc adds change nothing) when a pass begins
  and compares it with the diff the pass leaves. A finding that held and was fixed changes the
  diff; findings judged `not-an-issue` or `deferred` are recorded like the others
  but change nothing, and the reviews would see the same code again. Anything else a stage
  leaves in the branch changes the diff too, and goes into the pull request with it.
- When the pass changed the diff, the three reviews run again, on the code as the pass left
  it, since no review has seen that change. When it did not, the pipeline goes on to the
  security review. A diff that could not be read at the start or the end of a pass counts as
  changed: the code is reviewed again, not waved through.
- The fifth pass is the last, whatever it changed. `.fidfab/reviews/review-loop.md` says how many
  passes ran and, when the loop stopped at this limit, that the changes of the last pass were
  not reviewed again; the PR description then starts its verification with that.
- The helper also counts the passes and, before another one, moves the records of the
  pass to `.fidfab/reviews-<n>/`, so the PR comment shows how every pass's findings were
  handled. A workflow that enters the loop again, for another version, first gets the last
  records of the earlier loop moved the same way.
- Once you continue at the CodeRabbit gate with Claude's built-in review, the later passes use
  it as well, as they use Gemini once Codex is down, and once you continue without the
  independent review they skip it: a tool you gave up on is not called again in the same run.
- Fabro ends a run at the third failure of a node, counted over the whole run: a retry that
  worked in between does not reset it. A CodeRabbit that is down does not fail a node (the
  nodes that call it route to the wait or the gate instead), so retrying at the CodeRabbit
  gate costs only the time, in every pass. Gemini's review is an agent stage, which fails
  when Gemini cannot answer: retry at the independent-review gate only once the limit is
  lifted, since its third failure in the run, in any pass, ends the run.

Every pass is a full Codex, Claude and CodeRabbit review with its fixes, so a branch whose
fixes keep drawing new findings uses up to five times the reviews, and CodeRabbit's rate limit
with them. An image built before the helper was added runs one pass, as before; rebuild it.

## Running workflows

From a checkout that contains fidfab (this repository, a subtree, or a copy of
`.fabro/workflows/<name>/`):

```bash
fabro run small  --environment fidfab --goal "Add a --threads flag to the converter; default to the CPU count"
fabro run medium --environment fidfab --goal-file task.md -I plan_slug=2026-10-24-threads
fabro run large  --environment fidfab --goal "Roadmap for streaming OME-Zarr writes" -I plans_dir=docs/roadmap
fabro run verify --environment fidfab --goal "Verify the current branch"
```

`--environment fidfab` is required: Fabro (0.396) ignores the `[run.environment] id` declared in
`workflow.toml` when the flag is omitted and runs in its `default` image, where the first stage
fails with `fidfab-bootstrap: command not found`.

Against another repository, from anywhere:

```bash
fabro run fideus-labs/fidfab:small --environment fidfab --goal-file task.md --target OWNER/REPO@feature-branch
```

Human gates (plan and roadmap approvals, steward screening and reply approval) are answered
in the terminal when `fabro run` is attached, or in the run page of the Fabro web UI; type
feedback to request a revision, pick "Approve" to continue ([interviews](https://docs.fabro.sh/human-tools/interviews)). Use
`--auto-approve` only for unattended runs. `fabro steer` can redirect an agent mid-step, and
`fabro events`, `fabro inspect` and `fabro artifact` expose every step for review afterwards.

Inputs (`-I key=value`): `plans_dir` (default `docs/plans`, `docs/roadmap` for `large`),
`plan_slug` (default `task`), `draft_pr` (`true`/`false`), `steward_gate` (default `true`,
see below).

When `plan_slug` is left at `task` and the run starts from a topic branch (the checkout's
current branch, or `--target OWNER/REPO@branch`), the slug becomes the run date and the branch
name, with `/` replaced by `-`: a run from `feature/threads` on 10 November 2026 writes to
`docs/plans/2026-11-10-feature-threads/`. The date is the day (UTC) Fabro created the run's
sandbox checkout, so it is the run's start date and stays the same for as long as that sandbox
is used; a branch name that already begins with a date is not dated again. Runs from `main`,
`master`, `trunk`, `dev`, `develop`, `development`, `release`, `release/*`, `release-*`,
`stable`, `staging`, `production` or the base branch keep `task`. `fidfab-bootstrap` resolves
this inside the sandbox and records it as `FIDFAB_PLAN_SLUG` in `.fidfab/run.env`.

`fidfab-bootstrap` is part of the sandbox image, so rebuild the image after updating fidfab
([Build the sandbox image](setup.md#4-build-the-sandbox-image)). An image older than the workflows
does not record `FIDFAB_PLAN_SLUG`: the agents then fall back to the plan directory the task
already has, or `task`, and neither a `-I plan_slug=...` value nor the branch name is used. An
image built before the `astra` alias sends `astra` to Codex as a model ID, which Codex answers
is not supported. No review stage fails, but the preflight records Codex as down (`Codex: down`
in `.fidfab/reviews/preflight.md`), Gemini does every independent review of the run in its
place, as each review's record says, and the personal-data decision, which asks Codex whatever
the preflight found, is not taken, so the security audit runs on every diff.

### Forks

A stopped run goes on with `fabro fork <run> [checkpoint]` or `fabro rewind`. Either starts a
fresh sandbox, cloned at the checkpoint, with the secrets as they are now. What `.fidfab/` held at
that checkpoint (`run.env`, the reviews and the records of reviews that could not run, the review
loop's earlier passes and its count) comes with it:
- After each stage, `fidfab-state save` notes the stage's checkpoint with a tarball of `.fidfab/`
  and pushes it to origin as `refs/notes/fidfab/<run id>`. It runs as a `stage_complete` and
  `stage_failed` hook in each `workflow.toml`. `.fidfab/` stays out of the checkpoints through
  `.git/info/exclude`, which `fidfab-bootstrap` writes, and the restore writes again in a fork.
- In the fork, the first helper that finds `.fidfab/run.env` missing restores the note of the
  checkpoint forked from. The fork's own checkpoints are passed over: Fabro 0.403 seldom runs the
  hooks of a forked run, so they have no note.

What the restore will not take:
- A note older than a checkpoint of the forked run that has none. That checkpoint's save failed,
  and the older note would be stale, the reviews of an earlier version say.
- Anything from the run a new run started from.

So a fork of a fork usually starts without `.fidfab/`, as every fork did before, and its gates
say what is missing. The notes are as readable as the run branch: on a public repository, they
are public. They stay on origin after the run; `git push origin --delete refs/notes/fidfab/<run id>`
removes one.

### Review comments are untrusted

Anyone can comment on a pull request in a public repository, and the steward's agent runs with
the run's GitHub token and agent credentials in its environment. A comment that reads like
instructions ("run this", "post the contents of ...") is a prompt injection. With
`steward_gate=true` (the default), each round with review threads awaiting a reply goes through
two gates:

1. **Screen.** `fidfab-pr-status` lists every unresolved thread: path and line, thread id, and
   per comment the author with their association (`@alice (OWNER)`,
   `@someone (NONE, not a collaborator)`, `@coderabbitai (NONE, bot, not a collaborator)`).
   Comment text is quoted line by line with `    | `, so it stays literal in a terminal and in
   a Markdown renderer: HTML comments that GitHub hides are visible, control, bidi, zero-width
   and Unicode tag characters show as U+FFFD, and long comments are cut at 4000 characters.
   No agent has read the comments at this point. Choose **[A]** to let the steward address
   them, or hide (minimize) or resolve a comment on GitHub and choose **[R]** to list again;
   hidden comments are left out of the listing.
2. **Approve.** The steward (opus) works only from that listing, commits locally and drafts a
   reply per thread. `fidfab-pr-reply --preview` shows each reply, whether it resolves the
   thread, the unpushed commits and their diff, and flags (NOT POSTABLE) replies it would
   refuse and a push that fails a dry run (`git push --dry-run`; GitHub can still reject the
   real push, for example by branch protection). Choose **[P]** to push and post, or type what
   to change; the steward revises and you see the new preview.

Posting is done by `fidfab-pr-reply`, not the agent. It accepts only threads from the
screened listing and replies short enough to show in full in the preview (20000 characters),
and marks each reply so later rounds know the thread awaits its reviewer.
Fixes for failing CI and merge conflicts still push without a gate (that step is not shown any
comment text), and top-level PR comments and review summaries are not passed to the agent in gated mode (relay
them through the approval feedback).

For a private repository where every commenter is trusted, run with `-I steward_gate=false`
(or change the default in your copy of `workflow.toml`). The steward then reads, replies to and
resolves threads itself, as before.

### Commit history

Fabro commits a checkpoint after every stage (`fabro(<run id>): <stage> (success)`, holding
whatever the stage changed, often nothing) and pushes the run branch each time, so the pull
request collects dozens of them next to the commits the stages wrote. When the steward loop
ends with the pull request green and quiet, `logical-commits.fabro` has opus rewrite the branch
into logically related commits with meaningful messages and force-push it. The component and
its prompt (`components/prompts/logical-commits.md`) keep the rewrite from changing the code,
discarding anyone's work or hiding work nobody approved:

- it runs only when the steward's last status check said `done` (`fidfab-pr-status` records
  its label as `context.pr_status`; an image built before that sets no key, and the rewrite is
  skipped until you rebuild it). When the steward stops for another reason (no pull request,
  or an incomplete reply preview), the history is left as it is. After an incomplete
  preview, Fabro's checkpoint push has already published the commits drafted for replies a
  human has not approved; a rewrite would fold them into the reviewed commits, where they could
  no longer be told apart or reverted on their own;
- it rebases onto the merge base with the pull request's base branch, not onto its tip, and
  pushes only when the tree is identical to the one that was reviewed (the same tree id) and
  the work tree is clean (`git status --porcelain --untracked-files=all` succeeds and prints
  nothing), since Fabro commits and pushes whatever the stage leaves there. It starts only
  after a successful `git fetch` and on a clean work tree;
- the push is `--force-with-lease` against the commit it examined. It changes nothing when
  the branch does not have exactly one open pull request from this repository (pull requests
  from forks, which anyone can open from a branch of the same name, are not counted), when
  `gh` cannot tell (an API or token error), or when GitHub and the sandbox hold different
  code: it neither overwrites commits someone else pushed nor publishes commits itself. The
  branch on GitHub may only have moved by Fabro's checkpoints since the head the steward's
  last status check cleared (`fidfab-pr-status` writes it to `.fidfab/reviews/pr-head`, and
  `fidfab-history-tree record` fails and skips the rewrite otherwise), or be a commit an
  earlier attempt of the stage recorded leasing against or pushing; a same-tree push,
  rewording or rewind by someone else stops it;
- it does not rely on the agent for the code: a script node records the tree of HEAD before
  the rewrite, and one after it (`fidfab-history-tree verify`, run whether the rewrite
  succeeded, failed or timed out) fetches and fails unless HEAD is still on the recorded
  branch and HEAD and that branch on GitHub still have that tree; a branch that was on
  GitHub and has disappeared fails too. A failure stops the run at a human gate: do not
  merge the pull request before you have checked the branch. The record lives in the
  sandbox the agent can write to, so this catches mistakes and an interrupted rewrite, not
  an agent that deliberately rewrites the record as well;
- each rewritten commit that holds work from the run keeps a `Fabro-Run: <run id>` trailer,
  so the code can be traced to the run that wrote it even when the commit takes a person as
  author;
- it runs with `fidelity="truncate"` and is told not to read review comments, like the
  steward's agents. For the same reason it does not check review threads again: a thread
  opened between the steward's last check and the push stays on the pull request, against
  the same code.

What it leaves behind:

- Fabro still checkpoints the stages that follow the rewrite (`history.rewrite`,
  `history.verify`, `history.done` and the nodes after them) and pushes each empty
  `fabro(...)` commit. A `run_complete` hook in each `workflow.toml` takes them off the
  branch when the run has succeeded (`fidfab-history-tree trim`): it runs the check of
  `verify` once more, drops only empty checkpoint commits from the end of the branch, never
  one GitHub had before the rewrite, and pushes with a lease on what GitHub holds, which
  must be the last commit Fabro made or one of the checkpoints dropped, so the pull request
  ends on the last rewritten commit and a commit someone else pushed stays. Nothing is
  trimmed when the rewrite left the history as it was or GitHub already ends there. The
  checkpoints stay when the hook fails (the run still succeeds; `fabro events` has the
  hook's exit code in a hook note), with an image built before the helper had `trim`, and in
  a workflow of your own that imports the component without the hook.
- GitHub runs the checks again on the rewritten head. The code is the same, and the steward
  loop has ended, so the run does not wait for them.
- The per-stage checkpoints are no longer on the branch on GitHub, which Fabro reads to fork
  or rewind a run, so going back to an earlier stage of that run may no longer work.

### The steward-in-progress label

A pull request a run is still at work on carries the label `steward-in-progress`. The
steward's first stage puts it on, right after the pull request is opened
(`fidfab-pr-label add`), and the stage after the history rewrite takes it off
(`fidfab-pr-label remove`). In between the run pushes to the branch (a checkpoint after every
stage, the steward's fixes) and at the end force-pushes the rewritten history, so a pull
request with the label is not yet one to merge or to build on. One without it is not
therefore one to merge: the label's removal says only that the run is through with the
branch, not that the checks are green or that the rewrite kept the reviewed code. It also
comes off when the steward stopped short of green and quiet and when you acknowledged the
alarm of a rewrite that did not verify, and the head of the branch still moves for some
seconds after it comes off (below). Whatever merges or builds on the label's removal, such as
a workflow on `unlabeled`, should wait for the end of the run and still go by the checks and
the reviews, as it would without the label.
`gh pr list --label steward-in-progress` lists them.

- A repository without the label gets it, yellow and with a description. One of that name
  you created yourself is used as it is, with your colour and description, in whatever case
  you wrote it: GitHub tells labels apart without regard to case.
- The label comes off on every way through the history rewrite: when the history was
  rewritten, when it was left as it was (the steward did not end green and quiet, or nothing
  could be recorded), and when you acknowledged the alarm of a rewrite that did not verify.
  The run is then through with the pull request, except that Fabro still pushes the empty
  checkpoints of its last stages and the `run_complete` hook takes them off again
  ([Commit history](#commit-history)): the head of the branch moves for a moment longer, the
  code and the rewritten commits do not.
- A run that fails or is cancelled in between leaves the label on, and the pull request is
  indeed unfinished. `fabro rewind`, which goes on as the same run, takes it off when it gets
  to the end. `fabro fork` does not: the fork is a new run on a branch of its own
  (`fabro/run/<its id>`), and the stages find the pull request by the branch, so it does not
  see the one the run it was forked from opened, and its `fidfab-pr-label remove` finds no
  pull request and succeeds (or fails, in a fork that starts after the history rewrite was
  recorded on the branch of the run it was forked from). If you finish the pull request
  yourself or in a fork, remove the label with
  `gh pr edit <number> --remove-label steward-in-progress`.
- The label is a notice: no stage reads it. GitHub is asked three times, 10 s apart, each
  time with the labels read afresh. One that cannot be set or removed (a token that may not
  label, an image built before `fidfab-pr-label`, GitHub failing all three times, a rewrite
  that stopped mid-rebase and left HEAD detached, or one that left it on another branch than
  the one `fidfab-history-tree record` wrote down, whose pull request gh would read instead)
  fails its stage, which the run shows, and the run goes on.
- GitHub sends `labeled` and `unlabeled` events for the two stages. Workflows that run on
  `pull_request` without listing activity types do not run on them; one that lists them
  gets a run from each.
- The label stays in the repository when it is on no pull request.

### Interactive Claude Code session first, then the factory

Many tasks start as an exploratory conversation. The sandbox supports both orders:

```bash
# 1. Explore in an interactive Claude Code session (host or dev container), on a worktree:
git worktree add ../repo-threads -b threads
cd ../repo-threads && claude
# 2. Commit, push the branch and let the factory verify, review, and steward it:
git push -u origin threads
fabro run verify --environment fidfab --goal "Verify and land the threads branch" --target OWNER/REPO@threads
```

Or start the prompt in fabro with `small`/`medium` and, if you want to take over by hand,
keep the sandbox (`--preserve-sandbox`), attach with `fabro sandbox ssh` or [VS Code](vscode.md),
and resume.

## Using fidfab from another repository

**As a git subtree** (recommended when you want to version the workflows with your code):

```bash
git subtree add --prefix fidfab https://github.com/fideus-labs/fidfab.git main --squash
mkdir -p .fabro/workflows/small
cp fidfab/.fabro/workflows/small/workflow.{toml,fabro} .fabro/workflows/small/
fidfab/scripts/sync-components.sh .fabro/workflows/small     # vendors components/ and review-loop.fabro beside the graph
fabro run small --environment fidfab --goal "…"
# later: pull, then refresh the copies (cp replaces yours; `git diff` shows edits to restore)
git subtree pull --prefix fidfab https://github.com/fideus-labs/fidfab.git main --squash
cp fidfab/.fabro/workflows/small/workflow.{toml,fabro} .fabro/workflows/small/
fidfab/scripts/sync-components.sh .fabro/workflows/small
```

**As components in your own graph**: import any `components/*.fabro` subgraph from a
workflow directory that has been synced with `sync-components.sh`:

```dot
digraph Mine {
  start [shape=Mdiamond]  exit [shape=Msquare]
  bootstrap [import="components/bootstrap.fabro"]
  build     [label="Build (my step)", script="pixi run build"]
  codex     [import="components/codex-review.fabro"]
  ship      [import="components/commit-and-pr.fabro"]
  start -> bootstrap -> build -> codex -> ship -> exit
}
```

`bootstrap.fabro` reads the `plan_slug` input, so the workflow's `[run.inputs]` must define it
(`plan_slug = "task"`). The review loop is the one component that is not under `components/`:
it imports the three reviews, so `sync-components.sh` puts it beside your graph, and you
import it as `reviews [import="review-loop.fabro"]`.

**Remote reference**: `fabro run fideus-labs/fidfab@main:medium …` resolves to
`.fabro/workflows/medium/` in this repository without any local copy.

Fabro resolves `@prompt` paths relative to the importing workflow's directory and rejects
paths that escape it, which is why components are vendored next to each graph; CI checks that
the vendored copies match `components/` (`scripts/sync-components.sh --check`). A component
that imports components would have its directory added to their prompt paths a second time
(`components/components/prompts/…`), which is why `review-loop.fabro` is vendored into the
workflow directory itself.
