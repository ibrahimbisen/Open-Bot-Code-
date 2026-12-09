use crate::skills::FolderProvider;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSkills {
    pub id: &'static str,
    pub cli_name: &'static str,
    pub skill_folders: &'static [&'static str],
}

const AGENTS: &str = ".agents/skills";
const CLAUDE: &str = ".claude/skills";

pub const PROVIDERS: &[ProviderSkills] = &[
    ProviderSkills { id: "codex", cli_name: "Codex CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "claude", cli_name: "Claude Code", skill_folders: &[CLAUDE] },
    ProviderSkills { id: "grok", cli_name: "Grok CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "opencode", cli_name: "OpenCode CLI", skill_folders: &[".opencode/skills", AGENTS, CLAUDE] },
    ProviderSkills { id: "antigravity", cli_name: "Antigravity CLI", skill_folders: &[".gemini/skills", AGENTS] },
    ProviderSkills { id: "cursor", cli_name: "Cursor CLI", skill_folders: &[".cursor/skills", CLAUDE, AGENTS] },
    ProviderSkills { id: "cline", cli_name: "Cline CLI", skill_folders: &[".cline/skills", ".clinerules/skills", AGENTS] },
    ProviderSkills { id: "pi", cli_name: "Pi CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "muse", cli_name: "Muse CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "inception", cli_name: "Pi CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "deepseek", cli_name: "Pi CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "openrouter", cli_name: "Pi CLI", skill_folders: &[AGENTS] },
    ProviderSkills { id: "hermes", cli_name: "Hermes Agent", skill_folders: &[AGENTS] },
    ProviderSkills { id: "acp", cli_name: "ACP agent", skill_folders: &[AGENTS] },
    ProviderSkills { id: "kimi", cli_name: "Kimi Code CLI", skill_folders: &[".kimi/skills", CLAUDE, ".codex/skills", AGENTS] },
    ProviderSkills { id: "devin", cli_name: "Devin CLI", skill_folders: &[".devin/skills", CLAUDE, AGENTS] },
    ProviderSkills { id: "copilot", cli_name: "GitHub Copilot CLI", skill_folders: &[".github/skills", AGENTS, CLAUDE] },
    ProviderSkills { id: "mistral", cli_name: "Mistral Vibe", skill_folders: &[".vibe/skills", AGENTS] },
];

pub fn provider(id: &str) -> Option<&'static ProviderSkills> {
    PROVIDERS.iter().find(|p| p.id == id)
}

pub fn workspace_skill_folders() -> Vec<String> {
    let mut folders: Vec<String> = Vec::new();
    for folder in PROVIDERS.iter().flat_map(|p| p.skill_folders.iter()) {
        if !folders.iter().any(|f| f == folder) {
            folders.push((*folder).to_owned());
        }
    }
    folders
}

impl FolderProvider {
    pub fn for_provider(id: &str) -> Option<Self> {
        let p = provider(id)?;
        Some(Self {
            reads: p.skill_folders.iter().map(|f| (*f).to_owned()).collect(),
            cli_name: p.cli_name.to_owned(),
            all_folders: workspace_skill_folders(),
        })
    }
}
