use crate::gate::{Gate, REPLY_ENDED, Verdict};
use crate::setup;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

pub const PROMPT_LINE: &str = "Codex: `gray codex-sub run \"JOB\"` hands one job to the real Codex in this folder, with its own tools, skills, plugins and image making. Use it when the person asks for it or the job needs something only it has. Give the bash call `timeout` 3600; `gray codex-sub run --help` has the options.";

pub const HELP: &str = "Hand one job to the real Codex, in this folder, and get its answer.\n\
usage: gray codex-sub run [options] \"JOB\"     (or JOB on stdin)\n\
       gray codex-sub extras                  list its skills and plugins\n\
\n\
  --continue ID     follow up on an earlier job\n\
  --read-only       look, change nothing\n\
  --edits           let it edit files and run commands in this folder, in its own sandbox\n\
  --allow COMMAND   let it run exactly this command outside that sandbox\n\
  --model NAME      an OpenAI model; its own default otherwise\n\
\n\
Write $NAME in JOB to use one of its skills. Ask for a picture to have it make one:\n\
that uses several times more of the plan than a normal reply.\n\
It uses the person's own Codex sign-in, settings and plan. Gray checks every tool\n\
call first, then Codex's own sandbox and approval rules decide. What those rules\n\
refuse is listed at the end: ask the person before you allow it.\n\
Stop it like any other command, then --continue it or leave it.";

const SIGN_IN_HINT: &str =
    "Codex is installed but not signed in. Run `codex login` in a terminal and retry.";
const INSIDE: &str = "GRAY_HANDED_OVER";
const POLL: Duration = Duration::from_millis(250);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const EXIT_GRACE: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Job {
    task: String,
    follow_up: Option<String>,
    read_only: bool,
    edits: bool,
    allow: Vec<String>,
    model: Option<String>,
}

pub fn prompt_line() -> &'static str {
    static READY: OnceLock<()> = OnceLock::new();
    if READY.get().is_none() {
        if std::env::var_os(INSIDE).is_some() || ready().is_err() {
            return "";
        }
        let _ = READY.set(());
    }
    PROMPT_LINE
}

pub fn run(args: &[String]) -> i32 {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return 0;
    }
    let outcome = parse(args).and_then(|job| {
        ready()?;
        hand_over(&job)
    });
    outcome.unwrap_or_else(|e| {
        eprintln!("{e}");
        1
    })
}

pub fn extras() -> i32 {
    match ready().and_then(|()| list_extras()) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

pub fn check_call() -> i32 {
    let mut stdin = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin);
    println!("{}", decide(&stdin));
    0
}

fn decide(stdin: &str) -> Value {
    let refuse = |reason: String| {
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }})
    };
    let Ok(call) = serde_json::from_str::<Value>(stdin) else {
        return refuse("Gray could not read this tool call".to_string());
    };
    let Some(gate) = Gate::from_env() else {
        return refuse("Gray could not check this tool call: no chat to ask".to_string());
    };
    let input = &call["tool_input"];
    let (name, args) = match call["tool_name"].as_str().unwrap_or("tool") {
        "Bash" => ("bash", input.clone()),
        "apply_patch" => ("apply_patch", json!({"input": input["command"]})),
        other => (other, input.clone()),
    };
    match gate.check(name, &args) {
        Verdict::Go => json!({}),
        Verdict::Refused(reason) => refuse(reason),
        Verdict::ReplyEnded => refuse(format!("{REPLY_ENDED}. Stop here.")),
    }
}

fn ready() -> Result<(), String> {
    let binary = setup::resolve_command().ok_or(setup::INSTALL_HINT)?;
    let status = Command::new(binary)
        .args(["login", "status"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("starting codex: {e}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(SIGN_IN_HINT.to_string()),
    }
}

fn parse(args: &[String]) -> Result<Job, String> {
    if std::env::var_os(INSIDE).is_some() {
        return Err("This already runs inside a handed-over job. Do the work here.".to_string());
    }
    let mut job = Job::default();
    let mut words: Vec<&str> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .ok_or_else(|| format!("{arg} needs a value\n\n{HELP}"))
        };
        match arg.as_str() {
            "--continue" => job.follow_up = Some(value()?),
            "--allow" => job.allow.push(value()?),
            "--model" => job.model = Some(value()?),
            "--read-only" => job.read_only = true,
            "--edits" => job.edits = true,
            "--" => words.extend(rest.by_ref().map(String::as_str)),
            other if other.starts_with("--") => {
                return Err(format!("unknown option {other}\n\n{HELP}"));
            }
            word => words.push(word),
        }
    }
    if job.read_only && (job.edits || !job.allow.is_empty()) {
        return Err("--read-only does not go with --edits or --allow".to_string());
    }
    job.task = words.join(" ");
    if job.task.trim().is_empty() {
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            return Err(HELP.to_string());
        }
        std::io::stdin()
            .read_to_string(&mut job.task)
            .map_err(|e| format!("reading the job: {e}"))?;
    }
    if job.task.trim().is_empty() {
        return Err(HELP.to_string());
    }
    Ok(job)
}

struct Codex {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<Value>,
    next_id: u64,
}

impl Codex {
    fn spawn(hook: Option<&str>) -> Result<Self, String> {
        let binary = setup::resolve_command().ok_or(setup::INSTALL_HINT)?;
        let mut command = Command::new(binary);
        command.arg("app-server");
        if let Some(hook) = hook {
            let hook = json!(hook);
            command
                .args(["-c", "features.hooks=true", "-c"])
                .arg(format!(
                    "hooks.PreToolUse=[{{hooks=[{{type=\"command\",command={hook},timeout=86400,\
                     onFailure=\"block\"}}]}}]"
                ));
        }
        let mut child = command
            .env(INSIDE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("starting codex: {e}"))?;
        let stdin = child.stdin.take().ok_or("codex has no input")?;
        let stdout = child.stdout.take().ok_or("codex has no output")?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(value) = serde_json::from_str(&line)
                    && tx.send(value).is_err()
                {
                    return;
                }
            }
        });
        let mut codex = Self {
            child,
            stdin,
            lines,
            next_id: 0,
        };
        codex.call(
            "initialize",
            json!({
                "clientInfo": {"name": "gray-codex-sub", "version": env!("CARGO_PKG_VERSION")},
                "capabilities": {"experimentalApi": true},
            }),
        )?;
        codex.send(&json!({"method": "initialized", "params": {}}));
        Ok(codex)
    }

    fn send(&mut self, frame: &Value) {
        let _ = self
            .stdin
            .write_all(format!("{frame}\n").as_bytes())
            .and_then(|()| self.stdin.flush());
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"id": id, "method": method, "params": params}));
        id
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.request(method, params);
        let end = Instant::now() + CALL_TIMEOUT;
        loop {
            match self.lines.recv_timeout(POLL) {
                Ok(line) if line["method"].is_string() => {
                    if !line["id"].is_null() {
                        self.not_supported(&line["id"]);
                    }
                }
                Ok(line) if line["id"] == id => {
                    return match line["error"]["message"].as_str() {
                        Some(error) => Err(format!("Codex did not start the job: {error}")),
                        None => Ok(line["result"].clone()),
                    };
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("Codex ended without an answer".to_string());
                }
                _ if Instant::now() > end => return Err(format!("Codex did not answer {method}")),
                _ => {}
            }
        }
    }

    fn not_supported(&mut self, id: &Value) {
        self.send(&json!({"id": id, "error": {
            "code": -32601, "message": "not supported by Gray",
        }}));
    }

    fn finish(self) {
        let Self {
            mut child, stdin, ..
        } = self;
        drop(stdin);
        let end = Instant::now() + EXIT_GRACE;
        while matches!(child.try_wait(), Ok(None)) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn hook_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("finding this plugin: {e}"))?;
    let exe = exe.to_string_lossy();
    let exe = exe.strip_suffix(" (deleted)").unwrap_or(&exe);
    Ok(format!("\"{exe}\" check-call"))
}

fn our_hook<'a>(listed: &'a Value, hook: &str) -> Option<&'a Value> {
    let hooks = listed["data"][0]["hooks"].as_array()?;
    hooks.iter().find(|h| h["command"] == hook)
}

fn unchecked() -> String {
    "Codex did not accept Gray's check on its tool calls, so the job was not started. Update Codex and retry."
        .to_string()
}

fn hand_over(job: &Job) -> Result<i32, String> {
    let hook = match Gate::from_env() {
        Some(_) => Some(hook_command()?),
        None => None,
    };
    let mut codex = Codex::spawn(hook.as_deref())?;
    let outcome = open(&mut codex, job, hook.as_deref()).and_then(|thread| {
        say(&format!("Codex job {thread}"));
        follow(&mut codex, job, &thread)
    });
    codex.finish();
    outcome
}

fn open(codex: &mut Codex, job: &Job, hook: Option<&str>) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("working folder: {e}"))?;
    let mut params = json!({"cwd": cwd});
    if job.read_only {
        params["sandbox"] = json!("read-only");
        params["approvalPolicy"] = json!("never");
    } else if job.edits {
        params["sandbox"] = json!("workspace-write");
    }
    if let Some(model) = &job.model {
        params["model"] = json!(model);
    }
    if let Some(hook) = hook {
        params["config"] = trust(codex, &cwd, hook)?;
    }
    let method = match &job.follow_up {
        Some(id) => {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            "thread/resume"
        }
        None => "thread/start",
    };
    let opened = codex.call(method, params)?;
    let thread = opened["thread"]["id"]
        .as_str()
        .ok_or("Codex opened no conversation")?
        .to_string();
    if let Some(hook) = hook {
        let listed = codex.call("hooks/list", json!({"threadId": thread}))?;
        if our_hook(&listed, hook).is_none_or(|h| h["trustStatus"] != "trusted") {
            return Err(unchecked());
        }
    }
    Ok(thread)
}

fn trust(codex: &mut Codex, cwd: &Path, hook: &str) -> Result<Value, String> {
    let listed = codex.call("hooks/list", json!({"cwds": [cwd]}))?;
    let ours = our_hook(&listed, hook).ok_or_else(unchecked)?;
    let key = ours["key"].as_str().ok_or_else(unchecked)?;
    Ok(json!({"hooks.state": {key: {"trusted_hash": ours["currentHash"]}}}))
}

fn follow(codex: &mut Codex, job: &Job, thread: &str) -> Result<i32, String> {
    let started = codex.call(
        "turn/start",
        json!({"threadId": thread, "input": [{"type": "text", "text": job.task}]}),
    )?;
    let turn = started["turn"]["id"].clone();
    let mut answer = String::new();
    let mut refused: Vec<String> = Vec::new();
    let mut stopping: Option<Instant> = None;
    loop {
        let line = match codex.lines.recv_timeout(POLL) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                if stopping.is_some_and(|since| since.elapsed() > EXIT_GRACE) {
                    return Ok(paused(thread));
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err("Codex ended without an answer".to_string());
            }
        };
        let method = line["method"].as_str().unwrap_or("");
        let params = &line["params"];
        if !method.is_empty() && !line["id"].is_null() {
            match reply(job, method, params) {
                Some((result, left_out)) => {
                    codex.send(&json!({"id": line["id"], "result": result}));
                    refused.extend(left_out);
                }
                None => codex.not_supported(&line["id"]),
            }
            continue;
        }
        if method == "hook/completed" && params["run"]["status"] == "blocked" {
            let reason = hook_reason(&params["run"]);
            if reason.contains(REPLY_ENDED) && stopping.is_none() {
                codex.request(
                    "turn/interrupt",
                    json!({"threadId": thread, "turnId": turn}),
                );
                stopping = Some(Instant::now());
            } else if stopping.is_none() {
                say(&format!("· refused: {}", one_line(&reason)));
            }
            continue;
        }
        if params["threadId"] != thread {
            continue;
        }
        let item = &params["item"];
        match method {
            "item/started" => {
                if let Some(step) = step(item) {
                    say(&step);
                }
            }
            "item/completed" if item["type"] == "agentMessage" => {
                answer = item["text"].as_str().unwrap_or("").to_string();
            }
            "item/completed" if item["type"] == "imageGeneration" => {
                if let Some(path) = item["savedPath"].as_str() {
                    say(&format!("· picture saved at {path}"));
                }
            }
            "turn/completed" if stopping.is_some() => return Ok(paused(thread)),
            "turn/completed" => {
                return Ok(finished(&params["turn"], &answer, &refused, thread));
            }
            _ => {}
        }
    }
}

fn reply(job: &Job, method: &str, params: &Value) -> Option<(Value, Option<String>)> {
    let why = one_line(params["reason"].as_str().unwrap_or(""));
    let declined = |what: String| {
        let what = format!("· {what} {why}").trim_end().to_string();
        (json!({"decision": "decline"}), Some(what))
    };
    match method {
        "item/commandExecution/requestApproval" => {
            let command = bare(params["command"].as_str().unwrap_or(""));
            if !command.is_empty() && job.allow.iter().any(|allowed| allowed.trim() == command) {
                return Some((json!({"decision": "accept"}), None));
            }
            Some(declined(match command.is_empty() {
                true => "reach the network".to_string(),
                false => command,
            }))
        }
        "item/fileChange/requestApproval" => {
            let root = params["grantRoot"].as_str().unwrap_or("files");
            Some(declined(format!("change {root}")))
        }
        "item/permissions/requestApproval" => Some((
            json!({"permissions": {}, "scope": "turn"}),
            Some(format!("· more access {why}").trim_end().to_string()),
        )),
        "mcpServer/elicitation/request" => Some((
            json!({"action": "decline", "content": null, "_meta": null}),
            Some(format!(
                "· {}: {}",
                params["serverName"].as_str().unwrap_or("connector"),
                one_line(params["message"].as_str().unwrap_or(""))
            )),
        )),
        _ => None,
    }
}

fn bare(command: &str) -> String {
    let inner = [" -lc ", " -c "]
        .iter()
        .find_map(|flag| command.split_once(flag))
        .filter(|(shell, _)| !shell.trim().contains(' '))
        .map_or(command, |(_, inner)| inner)
        .trim();
    for quote in ['\'', '"'] {
        if let Some(text) = inner
            .strip_prefix(quote)
            .and_then(|text| text.strip_suffix(quote))
            && !text.contains(quote)
        {
            return text.to_string();
        }
    }
    inner.to_string()
}

fn hook_reason(run: &Value) -> String {
    let entries = run["entries"].as_array().into_iter().flatten();
    entries
        .filter_map(|entry| entry["text"].as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(100).collect()
}

fn say(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}").and_then(|()| out.flush());
}

fn step(item: &Value) -> Option<String> {
    let said = |key: &str| item[key].as_str().unwrap_or("");
    let text = match item["type"].as_str()? {
        "commandExecution" => format!("run {}", bare(said("command"))),
        "fileChange" => {
            let paths: Vec<&str> = item["changes"]
                .as_array()?
                .iter()
                .filter_map(|change| change["path"].as_str())
                .collect();
            format!("edit {}", paths.join(", "))
        }
        "mcpToolCall" => format!("{} {}", said("server"), said("tool")),
        "webSearch" => format!("search the web {}", said("query")),
        "imageView" => format!("look at {}", said("path")),
        "imageGeneration" => "make a picture".to_string(),
        "collabAgentToolCall" => format!("{} {}", said("tool"), said("prompt")),
        _ => return None,
    };
    Some(format!("· {}", one_line(&text)))
}

fn finished(turn: &Value, answer: &str, refused: &[String], id: &str) -> i32 {
    let failed = turn["status"] != "completed";
    if failed {
        let why = turn["error"]["message"].as_str();
        let why = why.or(turn["status"].as_str()).unwrap_or("no reason given");
        say(&format!("\nCodex stopped: {why}"));
    }
    if !answer.is_empty() {
        say(&format!("\nCodex's answer:\n{answer}"));
    } else if !failed {
        say("\nCodex ended without an answer.");
    }
    if !refused.is_empty() {
        say(&format!(
            "\nRefused by Codex's own rules, since nobody was there to ask:\n{}\n\
             If the person agrees, --continue {id} with --edits, or with --allow and that exact command.",
            refused.join("\n")
        ));
    }
    say(&format!("\nFollow up with --continue {id}"));
    i32::from(failed)
}

fn paused(id: &str) -> i32 {
    say(&format!(
        "\nPaused: {REPLY_ENDED}.\nGo on with: gray codex-sub run --continue {id} \"Go on\", \
         with the bash call's `timeout` at 3600 so the reply stays open."
    ));
    3
}

fn list_extras() -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("working folder: {e}"))?;
    let mut codex = Codex::spawn(None)?;
    let skills = codex.call("skills/list", json!({"cwds": [cwd]}));
    let plugins = codex.call("plugin/installed", json!({"cwds": [cwd]}));
    codex.finish();
    let skills = skills?;
    let on = |entry: &&Value| entry["enabled"] == true;
    let skills: Vec<String> = flat(&skills["data"], "skills")
        .filter(on)
        .filter_map(|skill| {
            let about = skill["shortDescription"]
                .as_str()
                .or(skill["description"].as_str())
                .unwrap_or("");
            Some(format!(
                "  ${}  {}",
                skill["name"].as_str()?,
                one_line(about)
            ))
        })
        .collect();
    let plugins: Vec<String> = match &plugins {
        Ok(listed) => flat(&listed["marketplaces"], "plugins")
            .filter(|plugin| plugin["installed"] == true)
            .filter(on)
            .filter_map(|plugin| Some(format!("  {}", plugin["name"].as_str()?)))
            .collect(),
        Err(_) => vec!["  this Codex does not list them".to_string()],
    };
    let rows = |rows: Vec<String>| match rows.is_empty() {
        true => "  none".to_string(),
        false => rows.join("\n"),
    };
    Ok(format!(
        "Skills, used by writing $NAME in the job:\n{}\n\nPlugins it has on:\n{}",
        rows(skills),
        rows(plugins)
    ))
}

fn flat<'a>(groups: &'a Value, key: &'a str) -> impl Iterator<Item = &'a Value> {
    let groups = groups.as_array().into_iter().flatten();
    groups.flat_map(move |group| group[key].as_array().into_iter().flatten())
}
