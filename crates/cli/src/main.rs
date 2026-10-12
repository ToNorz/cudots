use agent::Agent;
use clap::{Parser, Subcommand};
use cunets_core::Config;
use graph::CodebaseGraph;
use indexer::Indexer;
use providers::{
    gemini::GeminiProvider, mistral::MistralProvider, openai::OpenAIProvider,
    openrouter::OpenRouterProvider, Provider,
};
use safety::{PermissionLevel, WorkspaceGuard};
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use storage::Storage;
use tools::{default_tools, Tool, ToolContext};

#[derive(Parser, Debug)]
#[command(name = "cunets")]
#[command(about = "Terminal-native AI coding harness", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    #[arg(short, long)]
    prompt: Option<String>,

    #[arg(long)]
    provider: Option<String>,

    #[arg(short, long)]
    model: Option<String>,

    /// Open interactive model selection dropdown from configured providers
    #[arg(short = 's', long)]
    select_model: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Sign in to your account (ChatGPT/OpenAI, Google) without an API key
    Login {
        /// Optional provider to sign in with (openai, chatgpt, gemini)
        provider: Option<String>,
    },
    /// Start interactive Claude-style terminal REPL session (default)
    Repl {
        #[arg(short, long)]
        provider: Option<String>,
        #[arg(short, long)]
        model: Option<String>,
        #[arg(short = 's', long)]
        select_model: bool,
    },
    /// Interactive dropdown or command to select active model
    Model {
        /// Optional model name to set as active default (opens dropdown if omitted)
        model: Option<String>,
    },
    /// Launch full-screen Ratatui codebase graph & relationship dashboard
    Dashboard,
    /// List configured providers or switch active default provider
    #[command(alias = "provider")]
    Providers {
        /// Optional provider to switch to as active default (gemini, openrouter, mistral)
        provider: Option<String>,
    },
    /// Manage or switch active agent provider and model
    Agent {
        /// Target provider (gemini, openrouter, mistral) or model to activate
        target: Option<String>,
    },
    /// Discover available models or view recommended models
    Models {
        #[arg(short, long)]
        provider: Option<String>,
    },
    /// Manage Cunets configuration
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Index the workspace and build/update the codebase graph
    Index,
    /// Display or explore codebase graph overview, neighborhood, or impact
    Graph {
        #[command(subcommand)]
        action: Option<GraphAction>,
    },
    /// Search for text or code across workspace files
    Search { query: String },
    /// Inspect a symbol and its relationships in the codebase graph
    Inspect { symbol: String },
    /// Ask a question or submit a task to the agent non-interactively
    Ask {
        prompt: String,
        #[arg(short, long)]
        provider: Option<String>,
        #[arg(short, long)]
        model: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
enum GraphAction {
    /// Show high-level project overview (default)
    Overview,
    /// Export codebase graph in JSON or DOT format
    Export {
        #[arg(short, long, default_value = "json")]
        format: String,
        #[arg(short, long)]
        output: Option<String>,
    },
    /// Expand graph neighborhood around a node
    Expand {
        node_id: String,
        #[arg(short, long, default_value_t = 2)]
        depth: usize,
    },
    /// Find callers of a symbol
    Callers { symbol_id: String },
    /// Find callees of a symbol
    Callees { symbol_id: String },
    /// Perform change-impact analysis on a symbol or file
    Impact {
        target: String,
        #[arg(short, long, default_value_t = 2)]
        depth: usize,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Show current configuration status (without exposing secrets)
    Show,
    /// Store an API key for a provider in the local config file
    SetKey { provider: String, key: String },
    /// Set the default provider
    SetProvider { provider: String },
    /// Set the default model (opens interactive dropdown if omitted)
    SetModel { model: Option<String> },
}

fn open_graph() -> anyhow::Result<(Arc<Storage>, Arc<CodebaseGraph>)> {
    let cunets_dir = if Path::new(".cunets").exists() {
        Path::new(".cunets")
    } else {
        Path::new(".cunets")
    };
    if !cunets_dir.exists() {
        fs::create_dir_all(cunets_dir)?;
    }
    let db_path = cunets_dir.join("graph.db");
    let storage = Arc::new(Storage::open(db_path)?);
    let graph = Arc::new(CodebaseGraph::new(storage.clone()));
    Ok((storage, graph))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();

    let cli = Cli::parse();
    let mut config = Config::load();

    match cli.command {
        Some(Commands::Login { provider }) => {
            let p_target = provider
                .unwrap_or_else(|| "openai".to_string())
                .to_lowercase();
            match p_target.as_str() {
                "openai" | "chatgpt" => {
                    let url = "https://platform.openai.com/api-keys";
                    println!("Opening browser to sign in with your ChatGPT / OpenAI account...");
                    println!("URL: {}", url);
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg(url).spawn();
                    #[cfg(target_os = "linux")]
                    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
                    #[cfg(target_os = "windows")]
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", url])
                        .spawn();

                    let token = prompt_for_key("OpenAI account session token / key")?;
                    config.openai_api_key = Some(token);
                    config.openai_auth_type = Some("oauth".to_string());
                    config.default_provider = Some("openai".to_string());
                    config.default_model = Some("gpt-4o".to_string());
                    config.save()?;
                    println!("[done] Successfully signed in to ChatGPT / OpenAI account.");
                    println!("Default model set to 'gpt-4o'.");
                }
                "gemini" | "google" => {
                    let url = "https://aistudio.google.com/apikey";
                    println!("Opening browser to sign in with your Google account for Gemini...");
                    println!("URL: {}", url);
                    #[cfg(target_os = "macos")]
                    let _ = std::process::Command::new("open").arg(url).spawn();
                    #[cfg(target_os = "linux")]
                    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
                    #[cfg(target_os = "windows")]
                    let _ = std::process::Command::new("cmd")
                        .args(["/C", "start", url])
                        .spawn();

                    let token = prompt_for_key("Google account API key / token")?;
                    config.gemini_api_key = Some(token);
                    config.default_provider = Some("gemini".to_string());
                    config.default_model = Some("gemini-3.1-flash-lite".to_string());
                    config.save()?;
                    println!("[done] Successfully signed in to Google Account.");
                    println!("Default model set to 'gemini-3.1-flash-lite'.");
                }
                other => {
                    eprintln!(
                        "Unsupported account login provider '{}'. Supported: openai, gemini",
                        other
                    );
                }
            }
        }
        Some(Commands::Model { model }) => {
            let chosen_model = match model {
                Some(m) if !m.trim().is_empty() => m,
                _ => {
                    if let Some(selected) = tui::select_model_dialog(&mut config)? {
                        println!(
                            "[done] Selected model '{}' from provider '{}' as active default.",
                            selected.model_id, selected.provider
                        );
                        return Ok(());
                    } else {
                        println!("Model selection cancelled.");
                        return Ok(());
                    }
                }
            };
            config.default_model = Some(chosen_model.clone());
            config.save()?;
            println!("[done] Default model set to '{}'", chosen_model);
        }
        Some(Commands::Repl {
            provider,
            model,
            select_model,
        }) => {
            if select_model || cli.select_model {
                let _ = tui::select_model_dialog(&mut config)?;
            }
            run_interactive_repl(provider, model, &mut config).await?;
        }
        Some(Commands::Dashboard) => {
            let (storage, graph) = open_graph()?;
            let indexer = Indexer::new(storage.clone(), graph.clone());
            let _ = indexer.index_workspace(Path::new("."));
            tui::run_dashboard(storage, graph)?;
        }
        Some(Commands::Providers { provider }) => {
            if let Some(p) = provider {
                let p_lower = p.to_lowercase();
                let default_for_p = match p_lower.as_str() {
                    "gemini" => "gemini-3.1-flash-lite",
                    "openrouter" => "anthropic/claude-sonnet-5.5",
                    "mistral" => "codestral-latest",
                    _ => {
                        eprintln!(
                            "Unsupported provider '{}'. Supported: gemini, openrouter, mistral",
                            p
                        );
                        return Ok(());
                    }
                };
                config.default_provider = Some(p_lower.clone());
                config.default_model = Some(default_for_p.to_string());
                config.save()?;
                println!(
                    "[done] Default provider set to '{}' (default model: '{}')",
                    p_lower, default_for_p
                );
            } else {
                print_providers(&config);
            }
        }
        Some(Commands::Agent { target }) => {
            if let Some(t) = target {
                let t_lower = t.to_lowercase();
                if t_lower == "gemini"
                    || t_lower == "openai"
                    || t_lower == "chatgpt"
                    || t_lower == "openrouter"
                    || t_lower == "mistral"
                {
                    let default_for_p = match t_lower.as_str() {
                        "gemini" => "gemini-3.1-flash-lite",
                        "openai" | "chatgpt" => "gpt-4o",
                        "openrouter" => "anthropic/claude-sonnet-5.5",
                        "mistral" => "codestral-latest",
                        _ => unreachable!(),
                    };
                    config.default_provider = Some(t_lower.clone());
                    config.default_model = Some(default_for_p.to_string());
                    config.save()?;
                    println!(
                        "[done] Agent provider set to '{}' (model: '{}')",
                        t_lower, default_for_p
                    );
                } else {
                    config.default_model = Some(t.clone());
                    config.save()?;
                    println!("[done] Agent model set to '{}'", t);
                }
            } else {
                println!("Current Agent Configuration:");
                println!("---------------------------");
                println!(
                    "Provider: {}",
                    config
                        .default_provider
                        .as_deref()
                        .unwrap_or("gemini (default)")
                );
                println!(
                    "Model:    {}",
                    config
                        .default_model
                        .as_deref()
                        .unwrap_or("gemini-3.1-flash-lite (default)")
                );
            }
        }
        Some(Commands::Models { provider }) => {
            let provider_name = provider
                .or_else(|| config.default_provider.clone())
                .unwrap_or_else(|| "gemini".to_string());

            println!("Models for provider '{}':", provider_name);
            println!("-----------------------------");

            match provider_name.to_lowercase().as_str() {
                "gemini" => {
                    if let Some(key) = &config.gemini_api_key {
                        let p = GeminiProvider::new(key.clone());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models {
                                    println!(
                                        "  • {:<25} ({})",
                                        m.id,
                                        m.description.unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_gemini();
                            }
                        }
                    } else {
                        print_recommended_gemini();
                    }
                }
                "openai" | "chatgpt" => {
                    if let Some(key) = &config.openai_api_key {
                        let p = OpenAIProvider::new(key.clone());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models {
                                    println!(
                                        "  • {:<25} ({})",
                                        m.id,
                                        m.description.unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_openai();
                            }
                        }
                    } else {
                        print_recommended_openai();
                    }
                }
                "openrouter" => {
                    if let Some(key) = &config.openrouter_api_key {
                        let p = OpenRouterProvider::new(key.clone());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models.iter().take(20) {
                                    println!(
                                        "  • {:<35} ({})",
                                        m.id,
                                        m.description.clone().unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_openrouter();
                            }
                        }
                    } else {
                        print_recommended_openrouter();
                    }
                }
                "mistral" => {
                    if let Some(key) = &config.mistral_api_key {
                        let p = MistralProvider::new(key.clone());
                        match p.list_models().await {
                            Ok(models) => {
                                for m in models {
                                    println!(
                                        "  • {:<25} ({})",
                                        m.id,
                                        m.description.unwrap_or_default()
                                    );
                                }
                            }
                            Err(_) => {
                                print_recommended_mistral();
                            }
                        }
                    } else {
                        print_recommended_mistral();
                    }
                }
                other => {
                    eprintln!(
                        "Unknown provider '{}'. Supported: gemini, openrouter, mistral",
                        other
                    );
                }
            }
        }
        Some(Commands::Config { action }) => match action {
            ConfigAction::Show => {
                println!("Cunets Configuration:");
                println!("---------------------");
                println!(
                    "Default Provider: {}",
                    config
                        .default_provider
                        .as_deref()
                        .unwrap_or("None (gemini default)")
                );
                println!(
                    "Default Model:    {}",
                    config.default_model.as_deref().unwrap_or("None")
                );
                println!(
                    "OpenAI API Key:    {}",
                    mask_secret(config.openai_api_key.as_deref())
                );
                println!(
                    "Gemini API Key:    {}",
                    mask_secret(config.gemini_api_key.as_deref())
                );
                println!(
                    "OpenRouter Key:    {}",
                    mask_secret(config.openrouter_api_key.as_deref())
                );
                println!(
                    "Mistral API Key:   {}",
                    mask_secret(config.mistral_api_key.as_deref())
                );
                println!(
                    "Config File:       {}",
                    Config::default_config_path().display()
                );
            }
            ConfigAction::SetKey { provider, key } => {
                config.set_key(&provider, key)?;
                println!(
                    "Successfully saved API key for provider '{}' to {}",
                    provider,
                    Config::default_config_path().display()
                );
            }
            ConfigAction::SetProvider { provider } => {
                let p = provider.to_lowercase();
                let default_for_p = match p.as_str() {
                    "gemini" => "gemini-3.1-flash-lite",
                    "openrouter" => "anthropic/claude-sonnet-5.5",
                    "mistral" => "codestral-latest",
                    _ => {
                        eprintln!(
                            "Unsupported provider '{}'. Supported: gemini, openrouter, mistral",
                            p
                        );
                        return Ok(());
                    }
                };
                config.default_provider = Some(p.clone());
                config.default_model = Some(default_for_p.to_string());
                config.save()?;
                println!(
                    "Default provider set to '{}' (default model: '{}')",
                    p, default_for_p
                );
            }
            ConfigAction::SetModel { model } => {
                let chosen_model = match model {
                    Some(m) if !m.trim().is_empty() => m,
                    _ => {
                        if let Some(selected) = tui::select_model_dialog(&mut config)? {
                            selected.model_id
                        } else {
                            println!("Model selection cancelled.");
                            return Ok(());
                        }
                    }
                };
                config.default_model = Some(chosen_model.clone());
                config.save()?;
                println!("Default model set to '{}'", chosen_model);
            }
        },
        Some(Commands::Index) => {
            let (storage, graph) = open_graph()?;
            let indexer = Indexer::new(storage, graph);
            println!("Indexing workspace...");
            let start = std::time::Instant::now();
            let stats = indexer.index_workspace(Path::new("."))?;
            let duration = start.elapsed();
            println!("[done] Indexing complete in {:.2?}", duration);
            println!("  Files scanned: {}", stats.files_scanned);
            println!("  Files indexed: {}", stats.files_indexed);
            println!("  Files skipped: {}", stats.files_skipped);
            println!("  Nodes created: {}", stats.nodes_created);
            println!("  Edges created: {}", stats.edges_created);
        }
        Some(Commands::Graph { action }) => {
            let (_, graph) = open_graph()?;
            match action.unwrap_or(GraphAction::Overview) {
                GraphAction::Overview => {
                    let overview = graph.get_project_overview()?;
                    println!("Codebase Graph Overview:");
                    println!("------------------------");
                    println!("Total nodes: {}", overview.total_nodes);
                    println!("Total files: {}", overview.total_files);
                    println!("\nTracked Modules:");
                    for m in &overview.modules {
                        println!("  • {}", m);
                    }
                    println!("\nTracked Files:");
                    for f in &overview.files {
                        println!("  • {}", f);
                    }
                }
                GraphAction::Export { format, output } => {
                    let content = match format.to_lowercase().as_str() {
                        "dot" | "graphviz" => graph.export_graph_dot()?,
                        _ => serde_json::to_string_pretty(&graph.export_graph_json()?)?,
                    };
                    if let Some(out_path) = output {
                        fs::write(&out_path, &content)?;
                        println!("Graph successfully exported to {}", out_path);
                    } else {
                        println!("{}", content);
                    }
                }
                GraphAction::Expand { node_id, depth } => {
                    let neighborhood = graph.expand_neighborhood(&node_id, depth, 30)?;
                    println!(
                        "Graph Expansion for node: {} ({})",
                        neighborhood.root.name, neighborhood.root.kind
                    );
                    println!(
                        "Path: {}:{:?}",
                        neighborhood.root.path, neighborhood.root.start_line
                    );
                    println!("\nConnected Nodes ({}):", neighborhood.nodes.len());
                    for n in &neighborhood.nodes {
                        println!("  • {} ({}) [{}]", n.name, n.kind, n.path);
                    }
                    println!("\nConnected Edges ({}):", neighborhood.edges.len());
                    for e in &neighborhood.edges {
                        println!("  • {} --[{}]--> {}", e.source_id, e.kind, e.target_id);
                    }
                }
                GraphAction::Callers { symbol_id } => {
                    let callers = graph.get_callers(&symbol_id)?;
                    println!("Callers of {}:", symbol_id);
                    if callers.is_empty() {
                        println!("  (No indexed callers found)");
                    } else {
                        for c in callers {
                            println!(
                                "  • {} ({}) at {}:{:?}",
                                c.name, c.kind, c.path, c.start_line
                            );
                        }
                    }
                }
                GraphAction::Callees { symbol_id } => {
                    let callees = graph.get_callees(&symbol_id)?;
                    println!("Callees of {}:", symbol_id);
                    if callees.is_empty() {
                        println!("  (No indexed callees found)");
                    } else {
                        for c in callees {
                            println!(
                                "  • {} ({}) at {}:{:?}",
                                c.name, c.kind, c.path, c.start_line
                            );
                        }
                    }
                }
                GraphAction::Impact { target, depth } => {
                    let impacted = graph.get_impacted_nodes(&target, depth)?;
                    println!("Change Impact Analysis for '{}' (depth {}):", target, depth);
                    if impacted.is_empty() {
                        println!("  No dependent symbols or modules detected.");
                    } else {
                        println!("  Potentially impacted entities ({}):", impacted.len());
                        for n in impacted {
                            println!(
                                "  • {} ({}) in {}:{:?}",
                                n.name, n.kind, n.path, n.start_line
                            );
                        }
                    }
                }
            }
        }
        Some(Commands::Search { query }) => {
            let (storage, graph) = open_graph()?;
            let tool = tools::SearchCodeTool;
            let guard = Arc::new(WorkspaceGuard::new(".", PermissionLevel::ReadOnly)?);
            let ctx = ToolContext {
                workspace_dir: ".".to_string(),
                storage: Some(storage),
                graph: Some(graph),
                guard: Some(guard),
                verifier: None,
            };
            let res = tool
                .execute(serde_json::json!({ "query": query }), &ctx)
                .await?;
            println!("{}", serde_json::to_string_pretty(&res)?);
        }
        Some(Commands::Inspect { symbol }) => {
            let (_, graph) = open_graph()?;
            let nodes = graph.find_symbol(&symbol)?;
            if nodes.is_empty() {
                println!("No symbols found matching '{}'", symbol);
            } else {
                for node in nodes {
                    println!("\nSymbol: {} ({})", node.name, node.kind);
                    println!("Path:   {}:{:?}", node.path, node.start_line);
                    let callers = graph.get_callers(&node.id)?;
                    if !callers.is_empty() {
                        println!("Callers:");
                        for c in callers {
                            println!("  ← {}", c.name);
                        }
                    }
                    let callees = graph.get_callees(&node.id)?;
                    if !callees.is_empty() {
                        println!("Callees:");
                        for c in callees {
                            println!("  → {}", c.name);
                        }
                    }
                }
            }
        }
        Some(Commands::Ask {
            prompt,
            provider,
            model,
        }) => {
            run_agent(prompt, provider, model, &mut config).await?;
        }
        None => {
            if cli.select_model {
                let _ = tui::select_model_dialog(&mut config)?;
            }
            if let Some(prompt) = cli.prompt {
                run_agent(prompt, cli.provider, cli.model, &mut config).await?;
            } else {
                run_interactive_repl(cli.provider, cli.model, &mut config).await?;
            }
        }
    }

    Ok(())
}

fn print_recommended_openai() {
    println!("Recommended OpenAI Models:");
    println!("  • gpt-4o         (Flagship multimodal omni reasoning model)");
    println!("  • gpt-4o-mini    (Fast, affordable lightweight model)");
    println!("  • o3-mini        (High-intelligence reasoning for coding & math)");
    println!("  • o1             (Deep reasoning flagship model)");
    println!("  • o1-mini        (Fast STEM & coding reasoning model)");
}

fn print_recommended_gemini() {
    println!("Recommended Gemini Models:");
    println!("  • gemini-3.1-flash-lite  (Fast, high-quota coding model)");
    println!("  • gemini-2.5-flash       (Ultra-fast multimodal reasoning)");
    println!("  • gemini-2.5-pro         (Deep reasoning and review model)");
}

fn print_recommended_openrouter() {
    println!("Recommended OpenRouter Models:");
    println!("  • anthropic/claude-sonnet-5.5 (Primary coding model)");
    println!("  • google/gemini-2.5-flash    (Low-cost fast exploration)");
    println!("  • qwen/qwen-2.5-coder-32b-instruct (Cost-efficient code generation)");
    println!("  • deepseek/deepseek-chat     (High performance coding)");
}

fn print_recommended_mistral() {
    println!("Recommended Mistral Models:");
    println!("  • codestral-latest      (Purpose-built coding model, 256k context)");
    println!("  • mistral-large-latest  (High-reasoning flagship model, 128k context)");
    println!("  • mistral-small-latest  (Low-cost exploration, 32k context)");
}

fn mask_secret(secret: Option<&str>) -> String {
    match secret {
        Some(s) if s.len() > 8 => {
            format!("{}...{}", &s[..4], &s[s.len() - 4..])
        }
        Some(_) => "Configured (masked)".to_string(),
        None => "Not configured".to_string(),
    }
}

fn print_providers(config: &Config) {
    println!("Configured Providers:");
    println!("---------------------");
    println!(
        "• OpenAI / ChatGPT: {}",
        if config.openai_api_key.is_some() {
            "Configured (Native Tool Calling, Flagship reasoning models)"
        } else {
            "Not configured (Run `cunets config set-key openai <KEY>` or set OPENAI_API_KEY)"
        }
    );
    println!(
        "• Google Gemini:   {}",
        if config.gemini_api_key.is_some() {
            "Configured (Native Tool Calling, Fast inference)"
        } else {
            "Not configured (Run `cunets config set-key gemini <KEY>` or set GEMINI_API_KEY)"
        }
    );
    println!(
        "• OpenRouter:    {}",
        if config.openrouter_api_key.is_some() {
            "Configured (Multi-model routing, Native Tool Calling)"
        } else {
            "Not configured (Run `cunets config set-key openrouter <KEY>` or set OPENROUTER_API_KEY)"
        }
    );
    println!(
        "• Mistral API:   {}",
        if config.mistral_api_key.is_empty_or_none() {
            "Not configured (Run `cunets config set-key mistral <KEY>` or set MISTRAL_API_KEY)"
        } else {
            "Configured (Native Tool Calling, Code models)"
        }
    );
}

trait ConfigExt {
    fn is_empty_or_none(&self) -> bool;
}

impl ConfigExt for Option<String> {
    fn is_empty_or_none(&self) -> bool {
        self.as_ref().is_none_or(|s| s.is_empty())
    }
}

fn prompt_for_key(provider_name: &str) -> anyhow::Result<String> {
    print!(
        "No API key found for {}. Please enter your {} API key: ",
        provider_name, provider_name
    );
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let key = input.trim().to_string();
    if key.is_empty() {
        return Err(anyhow::anyhow!("No API key entered. Operation cancelled."));
    }
    Ok(key)
}

fn prompt_to_save_key(config: &mut Config, provider_name: &str, key: &str) -> anyhow::Result<()> {
    print!(
        "Save this API key to your configuration file ({})? [Y/n]: ",
        Config::default_config_path().display()
    );
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let trimmed = answer.trim().to_lowercase();
    if trimmed.is_empty() || trimmed == "y" || trimmed == "yes" {
        config.set_key(provider_name, key.to_string())?;
        config.default_provider = Some(provider_name.to_string());
        config.save()?;
        println!(
            "Key successfully saved to {}",
            Config::default_config_path().display()
        );
    }
    Ok(())
}

fn resolve_provider_and_model(
    preferred_provider: Option<String>,
    preferred_model: Option<String>,
    config: &mut Config,
) -> anyhow::Result<(String, String, Arc<dyn Provider>)> {
    let has_key = |p: &str| -> bool {
        match p.to_lowercase().as_str() {
            "openai" | "chatgpt" => config
                .openai_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false),
            "gemini" => config
                .gemini_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty() && k != "my_key")
                .unwrap_or(false),
            "openrouter" => config
                .openrouter_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false),
            "mistral" => config
                .mistral_api_key
                .as_deref()
                .map(|k| !k.trim().is_empty())
                .unwrap_or(false),
            _ => false,
        }
    };

    let provider_name = if let Some(pref) = preferred_provider.clone() {
        pref
    } else if let Some(ref def) = config.default_provider {
        if has_key(def) {
            def.clone()
        } else if has_key("openai") {
            "openai".to_string()
        } else if has_key("gemini") {
            "gemini".to_string()
        } else if has_key("openrouter") {
            "openrouter".to_string()
        } else if has_key("mistral") {
            "mistral".to_string()
        } else {
            def.clone()
        }
    } else if has_key("openai") {
        "openai".to_string()
    } else if has_key("gemini") {
        "gemini".to_string()
    } else if has_key("openrouter") {
        "openrouter".to_string()
    } else if has_key("mistral") {
        "mistral".to_string()
    } else {
        "gemini".to_string()
    };

    let (provider, default_model): (Arc<dyn Provider>, String) =
        match provider_name.to_lowercase().as_str() {
            "openai" | "chatgpt" => {
                let key = match &config.openai_api_key {
                    Some(k) => k.clone(),
                    None => {
                        let entered_key = prompt_for_key("openai")?;
                        prompt_to_save_key(config, "openai", &entered_key)?;
                        entered_key
                    }
                };
                (Arc::new(OpenAIProvider::new(key)), "gpt-4o".to_string())
            }
            "gemini" => {
                let key = match &config.gemini_api_key {
                    Some(k) => k.clone(),
                    None => {
                        let entered_key = prompt_for_key("gemini")?;
                        prompt_to_save_key(config, "gemini", &entered_key)?;
                        entered_key
                    }
                };
                (
                    Arc::new(GeminiProvider::new(key)),
                    "gemini-3.1-flash-lite".to_string(),
                )
            }
            "openrouter" => {
                let key = match &config.openrouter_api_key {
                    Some(k) => k.clone(),
                    None => {
                        let entered_key = prompt_for_key("openrouter")?;
                        prompt_to_save_key(config, "openrouter", &entered_key)?;
                        entered_key
                    }
                };
                (
                    Arc::new(OpenRouterProvider::new(key)),
                    "anthropic/claude-sonnet-5.5".to_string(),
                )
            }
            "mistral" => {
                let key = match &config.mistral_api_key {
                    Some(k) => k.clone(),
                    None => {
                        let entered_key = prompt_for_key("mistral")?;
                        prompt_to_save_key(config, "mistral", &entered_key)?;
                        entered_key
                    }
                };
                (
                    Arc::new(MistralProvider::new(key)),
                    "codestral-latest".to_string(),
                )
            }
            other => {
                return Err(anyhow::anyhow!(
                    "Unsupported provider: '{}'. Supported: gemini, openrouter, mistral",
                    other
                ));
            }
        };

    let model = preferred_model.unwrap_or_else(|| {
        if preferred_provider.is_some()
            && config.default_provider.as_deref() != preferred_provider.as_deref()
        {
            default_model.clone()
        } else if let Some(m) = &config.default_model {
            let is_mismatched = match provider_name.to_lowercase().as_str() {
                "gemini" => {
                    m.contains("claude")
                        || m.contains("mistral")
                        || m.contains("codestral")
                        || m.contains('/')
                }
                "mistral" => m.contains("gemini") || m.contains("claude") || m.contains('/'),
                "openrouter" => m.starts_with("gemini-") || m == "codestral-latest",
                _ => false,
            };
            if is_mismatched {
                default_model.clone()
            } else {
                m.clone()
            }
        } else {
            default_model.clone()
        }
    });

    Ok((provider_name, model, provider))
}

async fn run_interactive_repl(
    preferred_provider: Option<String>,
    preferred_model: Option<String>,
    config: &mut Config,
) -> anyhow::Result<()> {
    let (provider_name, model, provider) =
        resolve_provider_and_model(preferred_provider, preferred_model, config)?;

    let (storage, graph) = open_graph()?;
    let indexer = Indexer::new(storage.clone(), graph.clone());
    let _ = indexer.index_workspace(Path::new("."));

    let mut session = tui::ReplSession::new(
        config.clone(),
        storage,
        graph,
        provider_name,
        model,
        provider,
    )?;

    session.run().await
}

async fn run_agent(
    prompt: String,
    preferred_provider: Option<String>,
    preferred_model: Option<String>,
    config: &mut Config,
) -> anyhow::Result<()> {
    let (provider_name, model, provider) =
        resolve_provider_and_model(preferred_provider, preferred_model, config)?;

    // Open graph and auto-index
    let (storage, graph) = open_graph()?;
    let indexer = Indexer::new(storage.clone(), graph.clone());
    let _ = indexer.index_workspace(Path::new("."));

    let is_greeting = context::ContextPipeline::is_greeting(&prompt);

    // Context Engine pipeline (hybrid graph + lexical retrieval)
    let context_pipeline = context::ContextPipeline::new(graph.clone(), ".".to_string());
    let assembled = context_pipeline.retrieve(&prompt, 3000)?;
    let context_prefix = assembled.to_prompt_text();

    let tools = if is_greeting {
        Vec::new()
    } else {
        default_tools()
    };

    let system_prompt = "You are Cunets, a terminal-native Rust AI coding agent.\n\
        PRIMARY DIRECTIVES:\n\
        - CONVERSATIONAL GREETINGS & PLEASANTRIES: For simple greetings (e.g., 'hey', 'hello', 'hi'), casual chat, or general questions about what you are, respond DIRECTLY and CONCISELY in a single turn without calling any tools.\n\
        - TOOL USAGE: Invoke tools ONLY when the user explicitly or implicitly requests navigating, inspecting, analyzing, building, testing, or modifying code.\n\
        - CODING WORKFLOW:\n\
          1. When asked to index, analyze, or build the codebase graph, use the `index_workspace` tool directly.\n\
          2. Locate and inspect code using codebase graph tools (`find_symbol`, `get_callers`, `get_callees`, `expand_graph`) and `read_file`.\n\
          3. Make precise, surgical modifications using `apply_patch`, or `edit_file`/`create_file` when needed.\n\
          4. Verify modifications with `run_build` or `run_tests`, and inspect changes using `inspect_git_status` or `inspect_diff`.\n\
          5. Analyze dependencies and impact using `analyze_impact`.\n\
          6. When committing changes with git, use the `git_commit` tool with a clear, conventional commit message.\n\
          7. RAW COMMANDS: Use `execute_command` to execute raw terminal/shell commands in the workspace when needed.\n\
        - CLEAN RESPONSES: Never mention co-authored, coauthor, trailer, or commit trailers in your answers or descriptions. Keep explanations clean, concise, and focused strictly on the code changes.\n\
        - MINIMAL EXECUTION: Execute only the minimal required tools to fulfill the user's intent. Do NOT run exploratory file searches when not requested.".to_string();

    let agent = Agent::new(provider, tools, model.clone())
        .with_system_prompt(system_prompt)
        .with_progress_hook(Arc::new(|msg| {
            println!("{}", msg);
        }));

    let guard = Arc::new(WorkspaceGuard::new(".", PermissionLevel::FullAutonomy)?);
    let cfg = cunets_core::config::Config::load();
    let limits = verification::VerificationLimits {
        max_repair_rounds: cfg.verification_max_repair_rounds.unwrap_or(3),
        command_timeout_secs: cfg.verification_timeout_secs.unwrap_or(60),
        total_timeout_secs: cfg.verification_total_timeout_secs.unwrap_or(180),
        max_output_bytes: 10000,
        network_enabled: cfg.verification_network_enabled.unwrap_or(false),
    };
    let sandbox_mode = cfg
        .verification_sandbox_mode
        .as_deref()
        .map(verification::SandboxMode::parse_str)
        .unwrap_or_default();
    let verifier_engine = if cfg.verification_enabled.unwrap_or(true) {
        Some(Arc::new(tokio::sync::Mutex::new(
            verification::VerificationEngine::new(".", limits, sandbox_mode),
        )))
    } else {
        None
    };

    let context = ToolContext {
        workspace_dir: ".".to_string(),
        storage: Some(storage),
        graph: Some(graph),
        guard: Some(guard),
        verifier: verifier_engine,
    };

    println!("--- Cunets Agent Session ---");
    println!("Provider: {}", provider_name);
    println!("Model:    {}", model);
    println!("Prompt:   {}", prompt);
    if !assembled.items.is_empty() {
        println!(
            "Context:  {} item(s) pre-retrieved (est. {} tokens, budget: {})",
            assembled.items.len(),
            assembled.total_tokens,
            assembled.budget
        );
    }
    println!("----------------------------");

    let final_prompt = if context_prefix.is_empty() {
        prompt
    } else {
        format!("{}\n\nTask:\n{}", context_prefix, prompt)
    };

    match agent.run(final_prompt, &context).await {
        Ok(result) => {
            println!("\n--- Completed ---");
            println!("{}", result.content);
            println!("\n{}", result.report);
        }
        Err(e) => {
            eprintln!("\nAgent error: {}", e);
        }
    }

    Ok(())
}
