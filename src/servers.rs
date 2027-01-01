//! Clusters of servers that run jobs: Kubernetes and Slurm. Kinwire only looks at them and tells agents how they are reached. Agents
//! use the same programs as the person, so what they may do without asking is decided where it is for every other command.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A context of `kubectl`, and the namespace for the jobs.
    Kubernetes { context: String, namespace: String },
    /// The computer one signs in to with `ssh`, and the partition, or nothing for the usual one.
    Slurm { host: String, partition: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub kind: Kind,
}

/// How it stands right now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stands {
    pub nodes: usize,
    /// Those that could take something.
    pub ready: usize,
    /// Jobs in its namespace, or those of the person.
    pub runs: usize,
    pub waits: usize,
}

/// These go to a shell on the way, or are read by a program that has options, so they can be nothing but names.
fn is_word(text: &str, more: &str) -> bool {
    let fine = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || more.contains(c);
    (1..=253).contains(&text.len()) && text.chars().all(fine) && !text.starts_with('-')
}

impl Server {
    pub fn check(&self) -> Result<()> {
        ensure!(crate::guard::is_slug(&self.name), "The name can use a-z, 0-9, - and _, up to 32 characters");
        match &self.kind {
            Kind::Kubernetes { context, namespace } => {
                // Such as `arn:aws:eks:eu-west-1:1234:cluster/prod` or `admin@home`.
                ensure!(is_word(context, ":/@"), "That is no name of a context. “kubectl config get-contexts” lists them");
                ensure!(is_word(namespace, ""), "A namespace has only letters, digits and -");
            }
            Kind::Slurm { host, partition } => {
                ensure!(is_word(host, "@"), "Write the computer as in ssh, such as hpc or ann@login.example.org");
                ensure!(partition.is_empty() || is_word(partition, ""), "That is no name of a partition");
            }
        }
        Ok(())
    }

    pub fn place(&self) -> String {
        match &self.kind {
            Kind::Kubernetes { context, namespace } => format!("Kubernetes, {context}, namespace {namespace}"),
            Kind::Slurm { host, partition } if partition.is_empty() => format!("Slurm, {host}"),
            Kind::Slurm { host, partition } => format!("Slurm, {host}, partition {partition}"),
        }
    }

    /// For the agent that leads.
    pub fn brief(&self) -> String {
        let how = match &self.kind {
            Kind::Kubernetes { context, namespace } => format!(
                "the Kubernetes cluster {}. Use `kubectl --context {context} --namespace {namespace}`, always with both, and give every job \
                 requests, limits and `ttlSecondsAfterFinished`",
                self.name
            ),
            Kind::Slurm { host, partition } => {
                let partition = if partition.is_empty() { String::new() } else { format!(" --partition={partition}") };
                format!(
                    "the Slurm cluster {}. Use `ssh {host} sbatch{partition} …`, `ssh {host} squeue --me` and `ssh {host} sacct`, always set \
                     `--time`, and compute nothing on {host} itself",
                    self.name
                )
            }
        };
        format!(
            "- Your user lets you run jobs on {how}. Others can depend on it and it can cost money: say what you are about to start and how \
             much it takes, touch only jobs you started, and remove them when they are done."
        )
    }
}

/// Runs something that may take a while, but not for ever. The path is that of the person, as an app has none of it.
fn ask(program: &str, args: &[&str], path: Option<&str>) -> Result<String> {
    let mut command = Command::new("/usr/bin/env");
    command.arg(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(path) = path {
        command.env("PATH", path);
    }
    let mut child = command.spawn().with_context(|| format!("{program} could not be started"))?;
    // Read beside it, as it would wait for ever with more to say than fits.
    let mut pipes = (child.stdout.take(), child.stderr.take());
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(pipe) = pipe {
                let _ = std::io::Read::read_to_end(&mut std::io::Read::take(pipe, 32 << 20), &mut text);
            }
            String::from_utf8_lossy(&text).into_owned()
        })
    };
    let out = read(pipes.0.take().map(|p| Box::new(p) as _));
    let wrong = read(pipes.1.take().map(|p| Box::new(p) as _));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("It does not answer");
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let (out, wrong) = (out.join().unwrap_or_default(), wrong.join().unwrap_or_default());
    if status.code() == Some(127) {
        bail!("{program} is not installed on this computer");
    }
    if !status.success() {
        let line = wrong.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("It does not answer");
        bail!("{}", crate::guard::one_line(line, 200));
    }
    Ok(out)
}

/// The contexts that `kubectl` has here.
pub fn contexts(path: Option<&str>) -> Result<Vec<String>> {
    let all = ask("kubectl", &["config", "get-contexts", "--output=name"], path)?;
    Ok(all.lines().map(str::trim).filter(|l| is_word(l, ":/@")).map(String::from).collect())
}

/// Looks at it, and changes nothing there.
pub fn look(server: &Server, path: Option<&str>) -> Result<Stands> {
    server.check()?;
    match &server.kind {
        Kind::Kubernetes { context, namespace } => {
            let get = |what: &[&str]| {
                let base = ["--context", context, "--namespace", namespace, "--request-timeout=10s", "get", "--output=json"];
                let text = ask("kubectl", &[&base[..], what].concat(), path)?;
                serde_json::from_str::<Value>(&text).context("kubectl gave an answer that makes no sense")
            };
            let jobs = get(&["jobs"])?;
            // Not everybody may look at the nodes, and jobs run all the same.
            Ok(kubernetes(&get(&["nodes"]).unwrap_or_default(), &jobs))
        }
        Kind::Slurm { host, partition } => {
            let only = if partition.is_empty() { String::new() } else { format!(" --partition={partition}") };
            let both =
                format!("sinfo --noheader --Node --format='%N %t'{only} && echo == && squeue --me --noheader --format=%T{only}");
            let args = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "--", host, &both];
            Ok(slurm(&ask("ssh", &args, path)?))
        }
    }
}

fn kubernetes(nodes: &Value, jobs: &Value) -> Stands {
    let list = |v: &Value| v["items"].as_array().cloned().unwrap_or_default();
    let nodes = list(nodes);
    let ready = |node: &&Value| {
        let all = node["status"]["conditions"].as_array().into_iter().flatten();
        node["spec"]["unschedulable"] != true && all.clone().any(|c| c["type"] == "Ready" && c["status"] == "True")
    };
    let jobs = list(jobs);
    let over = |job: &Value| {
        let all = job["status"]["conditions"].as_array().into_iter().flatten();
        all.clone().any(|c| matches!(c["type"].as_str(), Some("Complete" | "Failed")) && c["status"] == "True")
    };
    let open = || jobs.iter().filter(|j| !over(j));
    let runs = open().filter(|j| j["status"]["ready"].as_u64().unwrap_or_default() > 0).count();
    Stands { nodes: nodes.len(), ready: nodes.iter().filter(ready).count(), runs, waits: open().count() - runs }
}

fn slurm(text: &str) -> Stands {
    let (nodes, jobs) = text.split_once("==\n").unwrap_or((text, ""));
    // One in several partitions is listed for each of them.
    let nodes: std::collections::BTreeMap<&str, &str> = nodes.lines().filter_map(|l| l.trim().split_once(' ')).collect();
    // A sign behind the state says more about it, and `*` that the node does not answer.
    let ready = |state: &&&str| !state.ends_with('*') && ["idle", "mix", "alloc", "comp"].iter().any(|s| state.starts_with(s));
    let jobs: Vec<&str> = jobs.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let runs = jobs.iter().filter(|j| matches!(**j, "RUNNING" | "COMPLETING")).count();
    Stands { nodes: nodes.len(), ready: nodes.values().filter(ready).count(), runs, waits: jobs.len() - runs }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kubernetes_server(context: &str, namespace: &str) -> Server {
        Server { name: "lab".into(), kind: Kind::Kubernetes { context: context.into(), namespace: namespace.into() } }
    }

    fn slurm_server(host: &str, partition: &str) -> Server {
        Server { name: "hpc".into(), kind: Kind::Slurm { host: host.into(), partition: partition.into() } }
    }

    #[test]
    fn only_names_reach_a_shell() {
        for fine in ["home", "admin@home", "arn:aws:eks:eu-west-1:1234:cluster/prod"] {
            kubernetes_server(fine, "default").check().unwrap();
        }
        slurm_server("ann@login.example.org", "gpu").check().unwrap();
        slurm_server("hpc", "").check().unwrap();
        for wrong in ["", "-oProxyCommand=x", "a b", "a;b", "$(x)", "a`b`", "a\nb", "a'b"] {
            assert!(slurm_server(wrong, "").check().is_err(), "{wrong:?}");
            assert!(wrong.is_empty() || slurm_server("hpc", wrong).check().is_err(), "{wrong:?}");
            assert!(kubernetes_server(wrong, "default").check().is_err() && kubernetes_server("home", wrong).check().is_err());
        }
    }

    #[test]
    fn nodes_and_jobs_of_kubernetes_are_counted() {
        let node = |ready: &str, off: bool| {
            json!({ "spec": { "unschedulable": off }, "status": { "conditions": [
                { "type": "MemoryPressure", "status": "False" }, { "type": "Ready", "status": ready }] } })
        };
        let nodes = json!({ "items": [node("True", false), node("True", true), node("Unknown", false)] });
        let jobs = json!({ "items": [
            { "status": { "active": 1, "ready": 1 } },
            { "status": { "active": 1, "ready": 0 } },
            { "status": {} },
            { "status": { "succeeded": 1, "conditions": [{ "type": "Complete", "status": "True" }] } },
            { "status": { "failed": 1, "conditions": [{ "type": "Failed", "status": "True" }] } },
        ] });
        assert_eq!(kubernetes(&nodes, &jobs), Stands { nodes: 3, ready: 1, runs: 1, waits: 2 });
        assert_eq!(kubernetes(&Value::Null, &Value::Null), Stands::default());
    }

    #[test]
    fn nodes_and_jobs_of_slurm_are_counted() {
        let text = "n1 idle\nn1 idle\nn2 mix-\nn3 down*\nn4 drain\nn5 alloc\nn6 idle*\n==\nRUNNING\nPENDING\nPENDING\n";
        assert_eq!(slurm(text), Stands { nodes: 6, ready: 3, runs: 1, waits: 2 });
        assert_eq!(slurm("==\n"), Stands::default());
    }

    #[test]
    fn what_goes_wrong_is_said_in_one_line() {
        let wrong = ask("sh", &["-c", "echo first >&2; echo 'no route to host' >&2; exit 1"], None).unwrap_err();
        assert_eq!(wrong.to_string(), "no route to host");
        assert!(ask("kinwire-has-no-such-program", &[], None).unwrap_err().to_string().contains("not installed"));
        assert_eq!(ask("sh", &["-c", "echo yes"], None).unwrap(), "yes\n");
        assert!(slurm_server("hpc", "gpu").brief().contains("ssh hpc sbatch --partition=gpu"));
    }
}
