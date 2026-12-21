# Portable pstack adaptation

This checkout installs pstack's full skill set in `.agents/skills/` and adapts the Cursor-specific mechanisms so other harnesses can run the workflows too. Nothing here requires Factory/Droid or Cursor.

## Harness mapping

| Cursor-specific mechanism | Portable replacement |
|---|---|
| `~/.cursor/rules/pstack-models.mdc` | `~/.agents/pstack-models.md` (plain markdown, same role lines). Skills read it if present. Any model ID your harness accepts for subagents is valid; `inherit-parent` and `auto` always mean the parent model with `model` omitted. |
| `subagent_type: "poteto-agent"` | Custom subagent if registered, otherwise spawn the harness's general-purpose subagent with `.agents/agents/poteto-agent.md` as the delegate prompt. |
| `subagent_type: "comment-sicko"` | Custom subagent if registered, otherwise spawn the harness's general-purpose subagent with `.agents/agents/comment-sicko.md`. |
| `subagent_type: generalPurpose` | The harness's general-purpose subagent (Cursor: `generalPurpose`; Droid: `worker`; Claude Code: `general-purpose`; other harnesses: their general worker). |
| `AskQuestion` | The harness's structured question tool when it has one (Cursor: `AskQuestion`; Droid: `AskUser`), otherwise a plain-text question. |
| `/loop` | The harness's loop/scheduler when it has one (Cursor: `/loop`), otherwise repeated turns or a background watcher. |
| `/create-skill` | The harness's skill-authoring command when it has one, otherwise author `SKILL.md` directly following the Agent Skills frontmatter rules. |
| Cursor cloud agent / `environment: "cloud"` / `cloud_base_branch` | Background or parallel subagents when supported, otherwise sequential workers. Use a local worktree or checkout when workers need local files or a specific base branch. |
| Cursor `/deslop`, `control-ui`, `control-cli` from `cursor-team-kit` | Installed as first-class skills in `.agents/skills/deslop`, `.agents/skills/control-ui`, and `.agents/skills/control-cli`. |
| `~/.cursor/projects/<slug>/agent-transcripts/...` | The active harness's workspace transcript or chat-history location. Read only the current workspace's history; never glob across other workspaces' private chats. |
| Cursor-specific model slug defaults | Keep the upstream defaults when your harness accepts them; otherwise map to the closest available model family/slug or use `auto`/`inherit-parent` and omit `model`. If a harness has no per-subagent model selection, run every role on the parent model and say so. |

## Subagents and docs

- Portable subagent prompts live in `.agents/agents/`.
- Harnesses with a custom-agent registry can wrap or import `poteto-agent` and `comment-sicko` from those files. Harnesses without one can include the file text in a general-purpose subagent kickoff; the skills also explicitly describe that fallback.
- `docs/` keeps the upstream pstack guide for reference. Relative links from the skills resolve here (for example `../../docs/guide/01-setup.md`).

## Expected layout

```text
.agents/
  skills/              # universal Agent Skills folder (60 pstack + 3 cursor-team-kit skills)
  agents/              # portable subagent prompt files
  docs/                # upstream docs + this file
  README.md
  LICENSE-pstack
  LICENSE-cursor-team-kit
```

Harnesses that read a different project skill folder (for example Claude Code's `.claude/skills/`) should link or copy `.agents/skills/` there. Keep `.agents/skills/` as the canonical copy.
