use serde_json::Value;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::thread;
use std::time::Duration;

pub(crate) struct TestDataRoot {
    pub(crate) path: PathBuf,
}

impl TestDataRoot {
    pub(crate) fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "riffra-headless-host-{}",
            riffra_core::new_instance_id()
        ));
        fs::create_dir(&path).expect("temporary data root should be created");
        Self { path }
    }
}

impl Drop for TestDataRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) struct RunningHost {
    pub(crate) child: Child,
    data_root: TestDataRoot,
}

pub(crate) fn safe_mode_resource_root(data_root: &Path) -> PathBuf {
    data_root.join("safe-mode-resources")
}

pub(crate) fn prepare_safe_mode_resource_root(data_root: &Path) -> PathBuf {
    let resource_root = safe_mode_resource_root(data_root);
    fs::create_dir_all(&resource_root).expect("Safe Mode resource root should be created");
    fs::write(
        resource_root.join("manifest.json"),
        br#"{"sourceRelease":"vtest","presets":[]}"#,
    )
    .expect("Safe Mode resource manifest should be written");
    resource_root
}

impl RunningHost {
    pub(crate) fn start(safe_mode: bool) -> Self {
        Self::start_with_args(safe_mode, &[])
    }

    pub(crate) fn start_with_args(safe_mode: bool, extra_args: &[&str]) -> Self {
        let data_root = TestDataRoot::new();
        let safe_mode_resources =
            safe_mode.then(|| prepare_safe_mode_resource_root(&data_root.path));
        let stdout = File::create(data_root.path.join("serve.stdout.log"))
            .expect("Host stdout log should be created");
        let stderr = File::create(data_root.path.join("serve.stderr.log"))
            .expect("Host stderr log should be created");
        let mut command = Command::new(env!("CARGO_BIN_EXE_riffra"));
        command
            .arg("--data-root")
            .arg(&data_root.path)
            .arg("serve")
            .args(extra_args)
            .stdout(stdout)
            .stderr(stderr);
        if safe_mode {
            command.arg("--safe-mode");
        }
        if let Some(resource_root) = &safe_mode_resources {
            command.env("RIFFRA_BUILTIN_INSTRUMENTS_ROOT", resource_root);
        }
        let mut child = command.spawn().expect("riffra serve should start");
        let endpoint = data_root.path.join("control").join("host.json");
        let mut endpoint_published = false;
        for _ in 0..200 {
            if endpoint.is_file() {
                endpoint_published = true;
                if host_is_discoverable(&data_root.path) {
                    return Self { child, data_root };
                }
            }
            if let Some(status) = child
                .try_wait()
                .expect("Host process status should be readable")
            {
                let stderr = fs::read_to_string(data_root.path.join("serve.stderr.log"))
                    .unwrap_or_else(|error| format!("could not read Host stderr: {error}"));
                panic!("riffra serve exited before publishing its endpoint ({status}): {stderr}");
            }
            thread::sleep(Duration::from_millis(50));
        }
        if endpoint_published {
            panic!("riffra serve did not become discoverable within ten seconds");
        }
        panic!("riffra serve did not publish its endpoint within ten seconds");
    }

    pub(crate) fn data_root(&self) -> &Path {
        &self.data_root.path
    }

    pub(crate) fn wait_for_shutdown(&mut self) {
        for _ in 0..200 {
            if self
                .child
                .try_wait()
                .expect("Host process status should be readable")
                .is_some()
            {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("riffra serve did not stop after host shutdown");
    }
}

impl Drop for RunningHost {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .expect("Host process status should be readable")
            .is_none()
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(crate) fn host_list() -> Output {
    Command::new(env!("CARGO_BIN_EXE_riffra"))
        .args(["host", "list"])
        .output()
        .expect("host list should start")
}

pub(crate) fn host_is_discoverable(data_root: &Path) -> bool {
    let output = host_list();
    if !output.status.success() {
        return false;
    }
    let Ok(hosts) = serde_json::from_slice::<Value>(&output.stdout) else {
        return false;
    };
    let data_root = data_root.to_string_lossy();
    hosts.as_array().is_some_and(|hosts| {
        hosts.iter().any(|host| {
            host.get("dataRoot").and_then(Value::as_str) == Some(data_root.as_ref())
                && host
                    .get("instanceId")
                    .and_then(Value::as_str)
                    .is_some_and(|instance_id| !instance_id.is_empty())
        })
    })
}

pub(crate) fn attached(instance_id: &str, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_riffra"))
        .args(["--attach", "--host", instance_id])
        .args(arguments)
        .output()
        .expect("attached command should start")
}

pub(crate) fn success_json(output: Output, operation: &str) -> Value {
    assert!(
        output.status.success(),
        "{operation} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "{operation} returned invalid JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

pub(crate) fn discovered_instance_id(data_root: &Path) -> String {
    let hosts = success_json(host_list(), "host list");
    let data_root_string = data_root.to_string_lossy();
    hosts
        .as_array()
        .expect("host list should return an array")
        .iter()
        .find(|host| {
            host.get("dataRoot").and_then(Value::as_str) == Some(data_root_string.as_ref())
        })
        .and_then(|host| host.get("instanceId").and_then(Value::as_str))
        .expect("the started Host should be discoverable")
        .to_owned()
}
