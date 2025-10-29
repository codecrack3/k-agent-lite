use std::collections::HashMap;
use std::env;
use std::fs;
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;
use anyhow::Result;
use colored::*;
use lazy_static::lazy_static;
use serde::{Deserialize, Serialize};
use tokio::time::sleep;
use termimad::MadSkin;
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;
use syntect::util::{as_24_bit_terminal_escaped, LinesWithEndings};

lazy_static! {
    static ref TOOL_REGISTRY: Mutex<HashMap<String, ToolDefinition>> = Mutex::new(HashMap::new());
    static ref VERBOSE: Mutex<bool> = Mutex::new(false);
    static ref SYNTAX_SET: SyntaxSet = SyntaxSet::load_defaults_newlines();
    static ref THEME_SET: ThemeSet = ThemeSet::load_defaults();
}

#[derive(Clone, Debug)]
struct ToolDefinition {
    code: String,
    description: String,
    parameters: serde_json::Value,
}

fn check_uvx_installed() -> bool {
    Command::new("uvx")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn show_banner() {
    let banner = r#"
╔══════════════════════════════════════════════════════════════════╗
║                                                                  ║
║   ██╗  ██╗      █████╗  ██████╗ ███████╗███╗   ██╗████████╗      ║
║   ██║ ██╔╝     ██╔══██╗██╔════╝ ██╔════╝████╗  ██║╚══██╔══╝      ║
║   █████╔╝█████╗███████║██║  ███╗█████╗  ██╔██╗ ██║   ██║         ║
║   ██╔═██╗╚════╝██╔══██║██║   ██║██╔══╝  ██║╚██╗██║   ██║         ║
║   ██║  ██╗     ██║  ██║╚██████╔╝███████╗██║ ╚████║   ██║         ║
║   ╚═╝  ╚═╝     ╚═╝  ╚═╝ ╚═════╝ ╚══════╝╚═╝  ╚═══╝   ╚═╝         ║
║                                                                  ║
║                 AI Agent with Dynamic Python Tools               ║
║                                                                  ║
╚══════════════════════════════════════════════════════════════════╝
"#;
    println!("{}", banner.green());
    println!();
}

fn show_uvx_installation_instructions() {
    println!("\n{}", "ERROR: uvx is not installed!".red().bold());
    println!("{}", "K-Agent Lite requires uvx to execute Python tools with automatic dependency management.\n".yellow());
    
    // Detect OS
    let os = env::consts::OS;
    
    println!("{}", "Installation Instructions:".cyan().bold());
    println!("{}", "=========================\n".cyan());
    
    match os {
        "macos" => {
            println!("{}", "For macOS:".green().bold());
            println!("  Using Homebrew:");
            println!("  $ {}\n", "brew install uv".bright_white());
            println!("  Or using curl:");
            println!("  $ {}\n", "curl -LsSf https://astral.sh/uv/install.sh | sh".bright_white());
        }
        "linux" => {
            println!("{}", "For Linux:".green().bold());
            println!("  Using curl:");
            println!("  $ {}\n", "curl -LsSf https://astral.sh/uv/install.sh | sh".bright_white());
            println!("  Or using wget:");
            println!("  $ {}\n", "wget -qO- https://astral.sh/uv/install.sh | sh".bright_white());
        }
        "windows" => {
            println!("{}", "For Windows:".green().bold());
            println!("  Using PowerShell:");
            println!("  > {}\n", "powershell -ExecutionPolicy ByPass -c \"irm https://astral.sh/uv/install.ps1 | iex\"".bright_white());
            println!("  Or using winget:");
            println!("  > {}\n", "winget install --id=astral-sh.uv -e".bright_white());
        }
        _ => {
            println!("{}", "For your operating system:".green().bold());
            println!("  Please visit: {}\n", "https://docs.astral.sh/uv/getting-started/installation/".bright_blue().underline());
        }
    }
    
    println!("{}", "After installation, restart your terminal and run this program again.".yellow());
    println!("{}", "\nFor more information, visit:".dimmed());
    println!("{}", "https://docs.astral.sh/uv/getting-started/installation/".bright_blue().underline());
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Tool {
    name: String,
    description: String,
    parameters: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Message {
    role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ToolCall {
    #[serde(default)]
    id: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    tool_type: Option<String>,
    function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FunctionCall {
    name: String,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct LLMResponse {
    choices: Vec<Choice>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Choice {
    message: Message,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenv::dotenv().ok();
    
    // Check if uvx is installed before proceeding
    if !check_uvx_installed() {
        show_uvx_installation_instructions();
        std::process::exit(1);
    }
    
    // Display banner
    show_banner();
    
    let model_name = env::var("LITELLM_MODEL").unwrap_or_else(|_| "gemini-2.5-flash".to_string());
    let max_tool_output_length = 5000;
    
    // Collect command-line arguments (skip the first one which is the program name)
    let args: Vec<String> = env::args().skip(1).collect();
    
    // Check for verbose flag
    let verbose = args.contains(&"-v".to_string()) || args.contains(&"--verbose".to_string());
    *VERBOSE.lock().unwrap() = verbose;
    
    // Filter out flags from arguments to get the actual task
    let task_args: Vec<String> = args.into_iter()
        .filter(|arg| arg != "-v" && arg != "--verbose")
        .collect();
    
    let user_input = if !task_args.is_empty() {
        // Use CLI arguments as the task
        task_args.join(" ")
    } else {
        // Fall back to interactive prompt
        println!("{}", "Describe the task you want to complete:".bold());
        let mut input = String::new();
        std::io::stdin().read_line(&mut input)?;
        input.trim().to_string()
    };
    
    if user_input.is_empty() {
        println!("{}", "Error: No task provided.".red().bold());
        return Ok(());
    }
    
    run_main_loop(user_input, &model_name, max_tool_output_length).await
}

fn render_markdown(text: &str) {
    let skin = MadSkin::default();
    let mut in_code_block = false;
    let mut code_language = String::new();
    let mut code_buffer = String::new();
    let mut text_buffer = String::new();

    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            if in_code_block {
                render_code_block(code_buffer.trim_end_matches('\n'), &code_language);
                code_buffer.clear();
                code_language.clear();
                in_code_block = false;
            } else {
                if !text_buffer.is_empty() {
                    skin.print_text(&text_buffer);
                    text_buffer.clear();
                }
                let lang = trimmed.trim_start_matches("```").trim();
                code_language = lang.to_string();
                in_code_block = true;
            }
            continue;
        }

        if in_code_block {
            code_buffer.push_str(line);
            code_buffer.push('\n');
        } else {
            text_buffer.push_str(line);
            text_buffer.push('\n');
        }
    }

    if in_code_block {
        render_code_block(code_buffer.trim_end_matches('\n'), &code_language);
    }

    if !text_buffer.is_empty() {
        skin.print_text(&text_buffer);
    }
}

fn format_tool_args(args: &serde_json::Value) -> String {
    // Check if this is a tool with code - format it nicely
    if let Some(obj) = args.as_object() {
        if let Some(code) = obj.get("code").and_then(|v| v.as_str()) {
            // This is a code creation tool - format it specially
            let mut result = String::new();
            result.push_str("{\n");
            
            // Add name if present
            if let Some(name) = obj.get("name").and_then(|v| v.as_str()) {
                result.push_str(&format!("  name: \"{}\"\n", name));
            }
            
            // Add description if present
            if let Some(desc) = obj.get("description").and_then(|v| v.as_str()) {
                result.push_str(&format!("  description: \"{}\"\n", desc));
            }
            
            // Add code with nice formatting
            result.push_str("  code:\n");
            result.push_str(&format!("```python\n{}\n```\n", code));
            
            // Add parameters if present
            if let Some(params) = obj.get("parameters") {
                result.push_str(&format!("  parameters: {}\n", serde_json::to_string_pretty(params).unwrap_or_default()));
            }
            
            result.push_str("}");
            return result;
        }
    }
    
    // For non-code args, just pretty print JSON
    serde_json::to_string_pretty(args).unwrap_or_else(|_| args.to_string())
}

fn render_code_block(code: &str, language: &str) {
    let language_token = language.trim();
    let syntax = if language_token.is_empty() {
        SYNTAX_SET.find_syntax_plain_text()
    } else {
        SYNTAX_SET
            .find_syntax_by_token(language_token)
            .or_else(|| SYNTAX_SET.find_syntax_by_extension(language_token))
            .unwrap_or_else(|| SYNTAX_SET.find_syntax_plain_text())
    };

    let theme = THEME_SET
        .themes
        .get("base16-ocean.dark")
        .or_else(|| THEME_SET.themes.get("InspiredGitHub"))
        .or_else(|| THEME_SET.themes.values().next())
        .expect("syntect default themes should be available");

    let header = if language_token.is_empty() {
        "```".to_string()
    } else {
        format!("```{}", language_token)
    };
    println!("{}", header.dimmed());

    let mut highlighter = HighlightLines::new(syntax, theme);
    for line in LinesWithEndings::from(code) {
        match highlighter.highlight_line(line, &SYNTAX_SET) {
            Ok(ranges) => {
                let escaped = as_24_bit_terminal_escaped(&ranges, true);
                print!("{}", escaped);
            }
            Err(_) => {
                print!("{}", line);
            }
        }
    }
    if !code.ends_with('\n') {
        println!();
    }

    println!("{}", "```".dimmed());
}

fn detect_api_keys() -> Vec<String> {
    let patterns = vec!["API_KEY", "ACCESS_TOKEN", "SECRET_KEY", "TOKEN", "APISECRET"];
    env::vars()
        .map(|(k, _)| k)
        .filter(|key| {
            let key_upper = key.to_uppercase();
            patterns.iter().any(|pattern| key_upper.contains(pattern))
        })
        .collect()
}

fn create_or_update_tool(
    name: String,
    code: String,
    description: String,
    parameters: serde_json::Value,
) -> Result<String> {
    // Store the tool definition in the registry
    let tool_def = ToolDefinition {
        code: code.clone(),
        description: description.clone(),
        parameters: parameters.clone(),
    };
    
    let mut registry = TOOL_REGISTRY.lock().unwrap();
    registry.insert(name.clone(), tool_def);
    
    if *VERBOSE.lock().unwrap() {
        println!("{}{}","Registered tool: ".green().bold(), name);
    }
    Ok(format!("Tool '{}' created/updated successfully.", name))
}

fn extract_dependencies(code: &str) -> Vec<String> {
    // Parse Python code to extract import statements
    let standard_libs = vec![
        "sys", "os", "json", "re", "time", "datetime", "math", "random",
        "collections", "itertools", "functools", "pathlib", "io", "typing",
        "urllib", "http", "email", "html", "xml", "csv", "sqlite3", "hashlib",
        "base64", "pickle", "copy", "string", "textwrap", "unicodedata", "struct",
    ];
    
    let mut deps = Vec::new();
    
    for line in code.lines() {
        let line = line.trim();
        
        // Match: import package or from package import ...
        if line.starts_with("import ") || line.starts_with("from ") {
            let parts: Vec<&str> = line.split_whitespace().collect();
            
            if parts.len() >= 2 {
                let pkg = if parts[0] == "from" {
                    // from package.module import something
                    parts[1].split('.').next().unwrap_or("")
                } else {
                    // import package or import package.module
                    parts[1].split('.').next().unwrap_or("")
                };
                
                // Filter out standard library packages and already added
                if !pkg.is_empty() && !standard_libs.contains(&pkg) && !deps.contains(&pkg.to_string()) {
                    deps.push(pkg.to_string());
                }
            }
        }
    }
    
    deps
}

fn map_dependencies_for_uvx(detected: &[String]) -> Vec<String> {
    let mut mapped: Vec<String> = Vec::new();

    for dep in detected {
        let mapped_name = match dep.as_str() {
            // Map google.* imports (top-level "google") to the desired uvx package name
            "google" => "google-genai".to_string(),
            // Map PIL imports to the Pillow distribution name
            "PIL" | "pillow" | "Pillow" => "Pillow".to_string(),
            other => other.to_string(),
        };

        if !mapped.iter().any(|existing| existing == &mapped_name) {
            mapped.push(mapped_name);
        }
    }

    mapped
}

fn execute_python_tool(tool_name: &str, code: &str, args: serde_json::Value) -> Result<String> {
    // Extract dependencies from the Python code
    let dependencies = extract_dependencies(code);
    // Map detected imports to the exact uvx package names we want to use
    let uvx_dependencies = map_dependencies_for_uvx(&dependencies);
    
    // Create a temporary Python script that imports and executes the tool
    let temp_dir = env::temp_dir();
    let script_path = temp_dir.join(format!("tool_{}.py", tool_name));
    
    // Build the full Python script
    let full_script = format!(
        r#"
import json
import sys
import io

# Redirect stdout to capture any debug prints from the tool
_original_stdout = sys.stdout
_captured_output = io.StringIO()

# Tool code
{}

# Parse arguments and call function
if __name__ == "__main__":
    try:
        # Capture any prints from the tool function
        sys.stdout = _captured_output
        
        args = json.loads(sys.argv[1])
        result = {}(**args)
        
        # Restore stdout and print only the JSON result
        sys.stdout = _original_stdout
        print(json.dumps({{"success": True, "result": result}}))
    except Exception as e:
        # Restore stdout in case of error
        sys.stdout = _original_stdout
        print(json.dumps({{"success": False, "error": str(e)}}))
"#,
        code, tool_name
    );
    
    // Write the script to file
    fs::write(&script_path, full_script)?;
    
    // Execute using uvx with dependencies
    let args_json = serde_json::to_string(&args)?;
    
    let mut cmd = Command::new("uvx");
    
    // Add --with flag if dependencies are detected
    if !dependencies.is_empty() {
        let detected_str = dependencies.join(",");
        if *VERBOSE.lock().unwrap() {
            println!("{}Detected dependencies: {}",
                "uvx: ".green().bold(),
                detected_str
            );
        }

        if !uvx_dependencies.is_empty() {
            let deps_str_for_uvx = uvx_dependencies.join(",");
            // Use exactly the mapped dependencies for uvx
            cmd.arg("--with").arg(deps_str_for_uvx.clone());
        }
    }
    
    // Add python command and script arguments
    cmd.arg("python")
        .arg(&script_path)
        .arg(&args_json);
    
    let output = cmd.output()?;

    // print output
    if *VERBOSE.lock().unwrap() {
        println!("{}{}", "Output: ".green().bold(), format!("{:?}", output).dimmed());
    }
    
    
    // Clean up the temporary file
    let _ = fs::remove_file(&script_path);
    
    if output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        
        // Try to find the last line that looks like valid JSON
        let json_line = stdout.lines()
            .rev()
            .find(|line| line.trim().starts_with('{') && line.trim().ends_with('}'))
            .unwrap_or(stdout.trim());
        
        let result: serde_json::Value = serde_json::from_str(json_line)
            .unwrap_or_else(|e| {
                if *VERBOSE.lock().unwrap() {
                    println!("{}Failed to parse JSON: {}", "Warning: ".yellow().bold(), e);
                    println!("{}Output was: {}", "Raw output: ".yellow().bold(), stdout);
                }
                serde_json::json!({"success": false, "error": format!("Failed to parse output: {}", e)})
            });
        
        if result["success"].as_bool().unwrap_or(false) {
            Ok(serde_json::to_string(&result["result"])?)
        } else {
            Ok(format!("Error executing tool: {}", result["error"]))
        }
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Ok(format!("Error executing Python tool: {}", stderr))
    }
}

fn serialize_tool_result(tool_result: serde_json::Value, max_length: usize) -> String {
    let serialized = match serde_json::to_string(&tool_result) {
        Ok(s) => s,
        Err(_) => tool_result.to_string(),
    };
    
    if serialized.len() > max_length {
        // Find a valid UTF-8 boundary at or before max_length
        let mut truncate_pos = max_length;
        while truncate_pos > 0 && !serialized.is_char_boundary(truncate_pos) {
            truncate_pos -= 1;
        }
        
        format!("{}{}{}{}{}",
            &serialized[..truncate_pos],
            "\n\n".to_string(),
            "(Note: Result was truncated to ".yellow(),
            truncate_pos,
            format!(" bytes out of {} total bytes.)", serialized.len()).yellow()
        )
    } else {
        serialized
    }
}

fn call_tool(function_name: &str, args: serde_json::Value) -> Result<String> {
    if *VERBOSE.lock().unwrap() {
        // do not print function name 'task_completed' if verbose is true
        if function_name != "task_completed" {
            println!("\n{}{}", "Calling tool: ".blue().bold(), function_name.green().bold());
        }
        
        // Format and render arguments nicely
        let formatted_args = format_tool_args(&args);
        if formatted_args.contains("```") {
            // Contains code blocks - render as markdown
            render_markdown(&formatted_args);
        } else {
            // Regular JSON - just print with indentation
            println!("{}", formatted_args.dimmed());
        }
        println!();
    }
    
    match function_name {
        "create_or_update_tool" => {
            let name = args["name"].as_str().unwrap_or("").to_string();
            let code = args["code"].as_str().unwrap_or("").to_string();
            let description = args["description"].as_str().unwrap_or("").to_string();
            let parameters = args["parameters"].clone();
            create_or_update_tool(name, code, description, parameters)
        }
        // "install_package" => {
        //     let package_name = args["package_name"].as_str().unwrap_or("").to_string();
        //     install_package(package_name)
        // }
        "task_completed" => {
            Ok("Task marked as completed.".to_string())
        }
        _ => {
            // Check if it's a dynamically registered tool
            let registry = TOOL_REGISTRY.lock().unwrap();
            if let Some(tool_def) = registry.get(function_name) {
                let code = tool_def.code.clone();
                drop(registry); // Release the lock before executing
                execute_python_tool(function_name, &code, args)
            } else {
                println!("{}{}",
                    "Error:".red().bold(),
                    format!(" Tool '{}' not found.", function_name).red()
                );
                Ok(format!("Tool '{}' not found.", function_name))
            }
        }
    }
}

fn get_available_tools() -> Vec<Tool> {
    let mut tools = vec![
        Tool {
            name: "create_or_update_tool".to_string(),
            description: "Creates or updates a tool with the specified name, code, description, and parameters. Import statements are automatically detected for uvx dependency isolation.".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "The tool name."},
                    "code": {"type": "string", "description": "The Python code for the tool. Should define a function with the same name as the tool."},
                    "description": {"type": "string", "description": "A description of the tool."},
                    "parameters": {
                        "type": "object",
                        "description": "A dictionary defining the parameters for the tool.",
                        "additionalProperties": {
                            "type": "object",
                            "properties": {
                                "type": {"type": "string", "description": "Data type of the parameter."},
                                "description": {"type": "string", "description": "Description of the parameter."}
                            },
                            "required": ["type", "description"]
                        }
                    }
                },
                "required": ["name", "code", "description", "parameters"]
            }),
        },
        Tool {
            name: "task_completed".to_string(),
            description: "Marks the current task as completed.".to_string(),
            parameters: serde_json::json!({"type": "object", "properties": {}, "required": []}),
        },
    ];
    
    // Add dynamically registered tools
    let registry = TOOL_REGISTRY.lock().unwrap();
    for (name, tool_def) in registry.iter() {
        tools.push(Tool {
            name: name.clone(),
            description: tool_def.description.clone(),
            parameters: tool_def.parameters.clone(),
        });
    }
    
    tools
}

async fn call_llm(
    model: &str,
    messages: &[Message],
    tools: &[Tool],
) -> Result<LLMResponse> {
    // Check for custom provider configuration first
    let custom_url = env::var("BASE_CUSTOM_URL").ok();
    let custom_model = env::var("BASE_CUSTOM_MODEL").ok();
    
    // Determine the provider and API endpoint based on custom config or model name
    let (api_url, api_key_env, model_name) = if let (Some(url), Some(custom_mdl)) = (custom_url, custom_model) {
        // Custom OpenAI-compatible provider
        // Check which API key env var to use (prefer CUSTOM_API_KEY, fallback to OPENAI_API_KEY)
        let api_key_env = if env::var("CUSTOM_API_KEY").is_ok() {
            "CUSTOM_API_KEY"
        } else {
            "OPENAI_API_KEY"
        }.to_string();
        (url, api_key_env, custom_mdl)
    } else if model.starts_with("openrouter/") {
        // OpenRouter provider
        let api_url = "https://openrouter.ai/api/v1/chat/completions".to_string();
        let api_key_env = "OPENROUTER_API_KEY".to_string();
        (api_url, api_key_env, model.strip_prefix("openrouter/").unwrap_or(model).to_string())
    } else if model.starts_with("gpt-") || model.starts_with("o1-") {
        // OpenAI provider
        let api_url = "https://api.openai.com/v1/chat/completions".to_string();
        let api_key_env = "OPENAI_API_KEY".to_string();
        (api_url, api_key_env, model.to_string())
    } else if model.starts_with("claude-") {
        // Anthropic provider
        let api_url = "https://api.anthropic.com/v1/messages".to_string();
        let api_key_env = "ANTHROPIC_API_KEY".to_string();
        (api_url, api_key_env, model.to_string())
    } else if model.starts_with("gemini-") {
        // Google Gemini AI Studio (OpenAI-compatible endpoint)
        let api_url = "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions".to_string();
        let api_key_env = "GEMINI_API_KEY".to_string();
        (api_url, api_key_env, model.to_string())
    } else {
        // Default to OpenAI-compatible endpoint
        let api_url = "https://api.openai.com/v1/chat/completions".to_string();
        let api_key_env = "OPENAI_API_KEY".to_string();
        (api_url, api_key_env, model.to_string())
    };

    let api_key = env::var(&api_key_env)
        .map_err(|_| anyhow::anyhow!("API key '{}' not found in environment", api_key_env))?;
    
    if *VERBOSE.lock().unwrap() {
        println!("{}Using provider: {}, model: {}, endpoint: {}",
            "DEBUG: ".yellow().bold(),
            api_key_env,
            model_name,
            api_url
        );
    }

    // Format tools for the API request
    let tools_json: Vec<serde_json::Value> = tools.iter().map(|tool| {
        serde_json::json!({
            "type": "function",
            "function": {
                "name": tool.name,
                "description": tool.description,
                "parameters": tool.parameters
            }
        })
    }).collect();

    // Build request body
    let mut request_body = serde_json::json!({
        "model": model_name,
        "messages": messages,
        "temperature": 0.7,
    });

    if !tools.is_empty() {
        request_body["tools"] = serde_json::json!(tools_json);
        request_body["tool_choice"] = serde_json::json!("auto");
    }

    // Make the API request
    let client = reqwest::Client::new();
    let mut request_builder = client
        .post(api_url)
        .header("Content-Type", "application/json")
        .header("Authorization", format!("Bearer {}", api_key));
    
    // OpenRouter requires additional headers
    if api_key_env == "OPENROUTER_API_KEY" {
        request_builder = request_builder
            .header("X-Title", "K-Agent Lite");

        // add body to the request
        request_body["provider"] = serde_json::json!({
            "sort": "latency"
        });
    }
    
    let response = request_builder
        .json(&request_body)
        .send()
        .await?;

    if !response.status().is_success() {
        let status = response.status();
        let error_text = response.text().await?;
        return Err(anyhow::anyhow!("API request failed with status {}: {}", status, error_text));
    }

    let llm_response: LLMResponse = response.json().await?;
    Ok(llm_response)
}

async fn run_main_loop(
    user_input: String,
    model_name: &str,
    max_tool_output_length: usize,
) -> Result<()> {
    let available_api_keys = detect_api_keys();
    
    let api_keys_info = if available_api_keys.is_empty() {
        "No API keys are available.\n\n".to_string()
    } else {
        format!(
            "Available API keys:\n{}\n\n",
            available_api_keys.join("\n")
        )
    };
    
    let system_prompt = format!(
        r#"
You are an AI assistant for Kai Agent Lite.

Available resources:
- API keys: {}

Tools:
- create_or_update_tool: Provide a function name, Python code (function must use the same name), description, and JSON-schema parameters.
- task_completed: Signal that the task is finished.

Guidelines:
- Keep all imports at the top of the function. uvx auto-detects them.
- Special case: If imports include google.generativeai (top-level 'google') and/or PIL, invoke exactly:
  `uvx --with google-genai,Pillow` (do not pass 'google' or 'PIL' to uvx).
- When need to get any information from the internet, use the requests library. and use a proxy like https://r.jina.ai/<domain> to get the information.
- Handle errors robustly and be concise.
- Use available API keys when helpful.

Example:
```python
def my_tool(param1: str) -> str:
    import requests
    return param1
```

Workflow:
1) Use existing tools when helpful
2) Create tools if required
3) Call created tools
4) Call task_completed() to finish
"#,
        api_keys_info
    );
    
    let mut messages = vec![
        Message {
            role: "system".to_string(),
            content: Some(system_prompt),
            tool_calls: None,
            name: None,
            tool_call_id: None,
        },
        Message {
            role: "user".to_string(),
            content: Some(user_input),
            tool_calls: None,
            name: None,
            tool_call_id: None,
        },
    ];
    
    let max_iterations = 50;
    
    for iteration in 1..=max_iterations {
        if *VERBOSE.lock().unwrap() {
            println!("{}{}",
                "Iteration ".bold(),
                format!("{} running...", iteration).bold()
            );
        }
        
        // Get available tools (including dynamically registered ones)
        let available_tools = get_available_tools();
        
        match call_llm(model_name, &messages, &available_tools).await {
            Ok(response) => {
                let response_message = response.choices.first().unwrap().message.clone();
                
                if let Some(content) = &response_message.content {
                    // Only print if content has actual non-whitespace text
                    let trimmed_content = content.trim();
                    if !trimmed_content.is_empty() {
                        println!("\n{}", "Your Result:".cyan().bold());
                        render_markdown(content);
                        println!();
                    }
                }
                
                messages.push(response_message.clone());
                
                if let Some(tool_calls) = response_message.tool_calls {
                    let mut task_completed = false;
                    
                    for tool_call in tool_calls {
                        let function_name = &tool_call.function.name;
                        let args: serde_json::Value = tool_call
                            .function
                            .arguments
                            .as_deref()
                            .map(|raw| serde_json::from_str(raw).unwrap_or_else(|_| serde_json::json!({})))
                            .unwrap_or_else(|| serde_json::json!({}));
                        
                        match call_tool(function_name, args) {
                            Ok(result) => {
                                let serialized_result = serialize_tool_result(serde_json::json!(result), max_tool_output_length);
                                // show print the result
                                if *VERBOSE.lock().unwrap() {
                                    // do not print result is empty
                                    if !result.is_empty() {
                                    println!("{}{}",
                                            "Result of ".cyan().bold(),
                                            format!("{}: {}", function_name, result)
                                        );
                                    }
                                }
                                
                                let tool_message = Message {
                                    role: "tool".to_string(),
                                    content: Some(serialized_result),
                                    tool_calls: None,
                                    name: Some(function_name.clone()),
                                    tool_call_id: tool_call.id.clone(),
                                };
                                messages.push(tool_message);
                                
                                if function_name == "task_completed" {
                                    task_completed = true;
                                }
                            }
                            Err(e) => {
                                println!("{}{}",
                                    "Error executing:".red().bold(),
                                    format!(" {}: {}", function_name, e)
                                );
                            }
                        }
                    }
                    
                    if task_completed {
                        // println!("{}", "Task completed.".green().bold());
                        break;
                    }
                }
            }
            Err(e) => {
                println!("{}{}",
                    "Error in main loop:".red().bold(),
                    e
                );
            }
        }
        
        sleep(Duration::from_secs(2)).await;
    }
    
    // println!("{}", "Max iterations reached or task completed.".yellow().bold());
    Ok(())
}
