---
name: gitea
description: Scroll's plan lives in Gitea (phases as milestones, features as issues with a checklist of commits) and its lasting knowledge in Stele. Use when the user asks what is to be done, what's left on a feature or phase, to start, resume or finish a feature, to file a bug or debt, or to record an open question; and after a commit that ticks off a checklist item.
---

# Scroll's plan in Gitea

Temporary information (roadmap, features to build, bugs, progress) lives in Gitea
issues and milestones on `git.formfl.be/florian/Scroll`. What stays true once the work
is done (architecture decisions, specs, build facts) lives in Stele under `project/scroll`.
Nothing about the plan is committed to the repo.

| Artifact | Is | Holds |
| --- | --- | --- |
| Milestone | a phase: Daily driver, Extensibility, Viewers, Workflow | the goal of the phase, in a sentence or two |
| Issue labelled `feature` | one feature | what it replaces or why, a link to its Stele design if it has one, and a checklist whose items are each one commit |
| Issue labelled `fork` | an open question | what is undecided, and which features it blocks |

**Work that belongs to no phase** is an issue with no milestone, labelled `bug` (something
behaves wrongly) or `debt` (it works, but duplication or a missing check was left
behind). The four labels are the whole set; do not invent a fifth.

All commands are `.claude/skills/gitea/gitea.sh`, run from the repo. It needs only
`curl` and `jq`, and reads the token from `~/.config/tea/config.yml`.

```
gitea.sh ls                             every phase + its issue counts
gitea.sh new|get|set|done <milestone>   create / read / replace / close a phase (new, set: body from stdin)
gitea.sh issues <milestone|->           its issues with state, labels and checklist progress (- : no milestone)
gitea.sh add <milestone|-> <label> <title>   open an issue (body from stdin)
gitea.sh label <#> <label>              add a label to an existing issue
gitea.sh body <#>                       read one issue
gitea.sh edit <#>                       replace its body (stdin)
gitea.sh tick <#> <item text>           tick the open checklist item starting with that text
gitea.sh comment <#>                    comment (stdin)
gitea.sh close <#>                      close it (stdin becomes the closing comment)
```

`set` and `edit` replace the whole text, so read it into a scratch file, edit that, then
send it back. Never hand-write a body into the command line.

## Rules

1. **Read before you build.** `issues <milestone>` for the state, `body <#>` for the
   feature, then the Stele design it links to. Search Stele for the area before
   designing anything new.
2. **Forks block features.** Do not build against an open `fork`. Ask Florian; record his
   answer by closing the fork with the reasoning as the closing comment, then write the
   decision into Stele (`architecture/`), since Stele is where it will be looked for.
3. **A checklist item is one commit.** If it needs two, split the item first with `edit`.
   An item found missing while building is added to the checklist, not done silently.
4. **Tick as you commit.** After each commit, `tick` its item. When the last item is
   ticked, `close` the feature naming the commit. Pushes to `main` also close issues
   named with `Closes #N` in a commit message.
5. **Harvest before closing.** A feature or phase is closed only after what outlives it
   (decisions, specs, traps hit while building) is written into Stele. The issue stays
   as the record of how it was built; Stele stays as the record of what is true.
6. **No design files in the repo.** A design worth keeping is a Stele note; a plan is a
   milestone or an issue.
