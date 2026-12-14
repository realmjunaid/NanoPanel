# NanoPanel skill for AI agents

This is an [Agent Skill](https://agentskills.io) that teaches an AI agent how to run a [NanoPanel](https://github.com/realmjunaid/NanoPanel) server: how projects, deploys, databases and containers work, which tool to use for each job, the safety rules, step-by-step recipes and a troubleshooting map.

It works with Claude Code, Codex, Cursor, OpenCode, Gemini CLI, Antigravity, Windsurf, GitHub Copilot, Hermes Agent and other agents that read `SKILL.md` skills.

- GitHub: https://github.com/realmjunaid/NanoPanel-Skill
- GitLab mirror: https://gitlab.com/realmjunaid/NanoPanel-Skill

## Step 1: install the skill

### Any agent (recommended)

Needs Node.js 22.20 or later. The installer asks which agents to install it for:

```bash
npx skills add realmjunaid/NanoPanel-Skill -g
```

Pick one agent with `-a`:

| Agent | Command | Installs into |
|---|---|---|
| Claude Code | `npx skills add realmjunaid/NanoPanel-Skill -g -a claude-code` | `~/.claude/skills/nanopanel` |
| Codex | `npx skills add realmjunaid/NanoPanel-Skill -g -a codex` | `~/.agents/skills/nanopanel` |
| Cursor | `npx skills add realmjunaid/NanoPanel-Skill -g -a cursor` | `~/.cursor/skills/nanopanel` |
| OpenCode | `npx skills add realmjunaid/NanoPanel-Skill -g -a opencode` | `~/.config/opencode/skills/nanopanel` |
| Gemini CLI | `npx skills add realmjunaid/NanoPanel-Skill -g -a gemini-cli` | `~/.gemini/skills/nanopanel` |
| Antigravity | `npx skills add realmjunaid/NanoPanel-Skill -g -a antigravity` | `~/.gemini/config/skills/nanopanel` |
| Windsurf | `npx skills add realmjunaid/NanoPanel-Skill -g -a windsurf` | `~/.codeium/windsurf/skills/nanopanel` |
| GitHub Copilot | `npx skills add realmjunaid/NanoPanel-Skill -g -a github-copilot` | `~/.copilot/skills/nanopanel` |
| Hermes Agent | `npx skills add realmjunaid/NanoPanel-Skill -g -a hermes-agent` | `~/.hermes/skills/nanopanel` |

From the GitLab mirror: `npx skills add https://gitlab.com/realmjunaid/NanoPanel-Skill -g`.

### Without Node.js

Clone the repo into your agent's skills folder from the table above. The folder must be named `nanopanel`. For Claude Code:

```bash
git clone https://github.com/realmjunaid/NanoPanel-Skill ~/.claude/skills/nanopanel
```

Update later with `npx skills update`, or `git pull` inside that folder.

## Step 2: connect the panel's MCP server

1. In NanoPanel, open **AI access** in the sidebar and make a key (`read`, `operate` or `full`).
2. Add the MCP server to your agent. The AI access page has a ready snippet for each agent. Claude Code:

   ```bash
   claude mcp add --transport http nanopanel https://<your panel>/mcp --header "Authorization: Bearer npk_..."
   ```

3. Ask your agent: *"Show me an overview of my NanoPanel server"*.

Keep the panel port private (Tailscale or an IP allowlist) and give each agent its own key with the lowest level it needs.

## What is inside

| File | What it is |
|---|---|
| `SKILL.md` | The core: how NanoPanel is built, the rules, and the common jobs |
| `references/workflows.md` | Step-by-step recipes: Node.js, Python, bots, WordPress, Laravel, static sites, AI agents, Compose apps, databases, backups, staging |
| `references/stacks.md` | Exact settings per framework (Next.js, Nuxt, NestJS, Express, Flask, FastAPI, Django, Streamlit, bots, Laravel, WordPress, static) and what a deploy does step by step |
| `references/troubleshooting.md` | The panel's exact error messages, symptoms, causes and fixes: 502 errors, failed deploys, SSL, DNS, slow server |
| `references/tools.md` | Every MCP tool with its arguments and the key level it needs |

The source of this skill is the `skills/nanopanel` folder in the NanoPanel repo; this repo is a copy of it. The panel's MCP server serves the same guide to agents without skills (`nanopanel_guide` tool and `nanopanel://guide/...` resources).

## License

AGPL-3.0-only, the same as NanoPanel.
