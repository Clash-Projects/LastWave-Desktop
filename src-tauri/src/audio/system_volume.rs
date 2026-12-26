//! Volume of a system output (a PulseAudio/PipeWire sink or a Windows playback device), for people
//! who route music through one of several, such as SteelSeries Sonar's channels.

pub struct SystemOutput {
    pub id: String,
    pub name: String,
}

#[cfg(target_os = "linux")]
mod platform {
    use super::SystemOutput;
    use std::time::Duration;

    /// PulseAudio's 100%.
    const FULL_VOLUME: f64 = 65_536.0;

    // shortcut: needs pactl (PulseAudio 16+ for JSON), talk to the server directly if a distro lacks it.
    async fn pactl(args: &[&str]) -> Option<Vec<u8>> {
        let output = tokio::process::Command::new("pactl")
            .args(args)
            // Some locales write decimal commas, which break the JSON.
            .env("LC_ALL", "C.UTF-8")
            .kill_on_drop(true)
            .output();
        let output = tokio::time::timeout(Duration::from_secs(2), output)
            .await
            .ok()?
            .ok()?;
        output.status.success().then_some(output.stdout)
    }

    /// Every sink with its volume, where the loudest channel counts and 1.0 is 100%.
    pub(super) fn parse_sinks(json: &[u8]) -> Vec<(SystemOutput, f64)> {
        let sinks: Vec<serde_json::Value> = serde_json::from_slice(json).unwrap_or_default();
        sinks
            .iter()
            .filter_map(|sink| {
                let id = sink["name"].as_str()?.to_string();
                let volume = sink["volume"]
                    .as_object()?
                    .values()
                    .filter_map(|channel| channel["value"].as_f64())
                    .fold(0.0, f64::max);
                let name = sink["description"].as_str().unwrap_or(&id).to_string();
                // Whole percents: 70% is stored as 69.9995%, which a phone would show as 69.
                let volume = (volume / FULL_VOLUME * 100.0).round() / 100.0;
                Some((SystemOutput { id, name }, volume.min(1.0)))
            })
            .collect()
    }

    async fn sinks() -> Vec<(SystemOutput, f64)> {
        pactl(&["-f", "json", "list", "sinks"])
            .await
            .map(|json| parse_sinks(&json))
            .unwrap_or_default()
    }

    pub async fn outputs() -> Vec<SystemOutput> {
        sinks().await.into_iter().map(|(output, _)| output).collect()
    }

    pub async fn volume(id: &str) -> Option<f64> {
        let sinks = sinks().await;
        sinks.into_iter().find(|(output, _)| output.id == id).map(|(_, volume)| volume)
    }

    pub async fn set_volume(id: &str, volume: f64) -> bool {
        let volume = (volume.clamp(0.0, 1.0) * FULL_VOLUME).round() as u32;
        pactl(&["set-sink-volume", id, &volume.to_string()]).await.is_some()
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::SystemOutput;
    use crate::audio::wasapi_engine::WasapiEngine;

    // shortcut: Windows only, the engine lists nothing on macOS until someone adds CoreAudio volume.
    pub async fn outputs() -> Vec<SystemOutput> {
        let devices = WasapiEngine::new().enumerate_devices().await;
        devices
            .into_iter()
            .map(|device| SystemOutput { name: device.display_name(), id: device.id })
            .collect()
    }

    pub async fn volume(id: &str) -> Option<f64> {
        WasapiEngine::new().get_hardware_volume(id).await
    }

    pub async fn set_volume(id: &str, volume: f64) -> bool {
        WasapiEngine::new().set_hardware_volume(id, volume).await
    }
}

pub use platform::{outputs, set_volume, volume};

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::platform::parse_sinks;

    #[test]
    fn reads_sink_names_and_loudest_channel() {
        let sinks = parse_sinks(
            br#"[{"name":"game","description":"Sonar - Game","volume":{"front-left":{"value":45875},"front-right":{"value":16384}}},
                {"name":"loud","volume":{"mono":{"value":98304}}}]"#,
        );
        let rows: Vec<_> = sinks
            .iter()
            .map(|(output, volume)| (output.id.as_str(), output.name.as_str(), *volume))
            .collect();
        assert_eq!(rows, [("game", "Sonar - Game", 0.7), ("loud", "loud", 1.0)]);
        assert!(parse_sinks(b"not json").is_empty());
    }
}
