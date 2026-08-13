# brain

Local plain-file knowledge store for agents and humans. Zero dependencies, single static binary, ~2ms per query.

One place for skills, API notes, memories, MCP notes — anything an agent might need. Nothing is injected automatically: agents call `brain` explicitly when told to remember something, recall context, or load a skill. A local, personalized RAG queried on demand.

## Install

```sh
cargo install --path .
```

Cross-platform (macOS / Linux / Windows) — pure `std`, no platform-specific code.

## Time is first-class

Every entry carries `created:` / `updated:` timestamps, written automatically. Ages show everywhere as `(2h)`, `(3d)`, `(5mo)` so stale knowledge is visible at a glance. Recent entries rank higher in search; `brain recall` with no terms returns the freshest memories first (`brain recent` does the same for any category).

Nothing is lost silently: overwriting or `rm`-ing an entry snapshots the previous version into `.trash/` (last 10 per entry, auto-pruned).

```sh
brain history memories deploy-strategy   # list saved versions
brain restore memories deploy-strategy   # roll back (or pass a ts= handle)
```

## Scopes

| scope  | location                | purpose |
|--------|-------------------------|---------|
| global | `~/.brain` (`$BRAIN_HOME` overrides) | machine-wide |
| local  | `<repo-root>/.brain`    | per project, auto-added to `.gitignore` on `brain init` |

The local folder name is configurable: `brain config set local-dir docs`.
Reads merge both scopes (local wins); writes go local when a local brain exists, else global. Force with `--local` / `--global`.

## Agent skills

`install-skill` / `uninstall-skill` manage **harness skills** (not brain entries) — the folder-and-frontmatter layout the agent runtime discovers, default Claude Code's `.claude/skills/<name>/SKILL.md`:

```sh
brain install-skill pr-review --desc "use when reviewing pull requests" --file body.md
brain install-skill pr-review              # no content = scaffold TODOs + print what to fill in
brain uninstall-skill pr-review            # removes; SKILL.md + helper files backed up to brain trash
```

Scope: local (`<repo>/.claude/skills/`, git-ignored automatically) when inside a git repo, else global (`~/.claude/skills/`); force with `--local` / `--global`. It eliminates hand-building the folder/frontmatter — the command scaffolds it right and prints instructions for finishing the skill. Recover uninstalled skills with `brain history claude-skills <name>`. Other harness? `brain config set skills-dir <relative/path>`.

## Storage

```
<brain>/<category>/<name>.md      entries (markdown + frontmatter)
<brain>/.trash/<category>/        previous versions of overwritten/removed entries
```

Categories are plain folders (defaults: `memories/ skills/ apis/ knowledge/ mcps/`; any new category is created on first `add`). Frontmatter: `description:`, `tags:`, `created:`, `updated:`. Edit files by hand freely — the CLI is just a front-end.

## Quick start

```sh
brain init                    # local brain in this repo (git-ignored)
brain init --global           # machine-wide brain

brain remember "deploys are blue-green on fly.io"
brain remember deploy-strategy "canary first"     # named (slug-like first arg)
brain recall deploy                               # or no terms = freshest first

brain add apis stripe --desc "payments notes" --file notes.md
brain apis stripe             # search within a category
brain get apis stripe         # print full entry (clean stdout)
brain get-skill release-checklist

brain search "stripe webhook" -n 20 --json        # --json on search/recall/recent/list/get
brain recent                  # what changed lately
brain list
```

`brain usage` prints the full agent-oriented manual — point agents at it.
