use super::{platform, types::score_output_device_name, AudioStreamer, CaptureBackendKind};
use crate::dsp::hardware_detect::HardwareChipProfile;
use cpal::traits::{DeviceTrait, HostTrait};
use cpal::Device;
use std::sync::atomic::Ordering;

impl AudioStreamer {
    pub fn available_input_names() -> Vec<String> {
        if platform::is_headless_ci() {
            return vec!["Pure Rust IPC Transport (/tmp/orchestria_audio.sock)".to_string()];
        }

        let mut list = Vec::new();
        let host = cpal::default_host();
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if let Ok(name) = d.name() {
                    let n = name.to_lowercase();
                    // Only virtual loopback sources (never real microphones).
                    let is_virtual_source = crate::driver::is_virtual_audio_device_name(&name)
                        || n.contains(".monitor");
                    if is_virtual_source && !n.contains("mic") && !list.contains(&name) {
                        list.push(name);
                    }
                }
            }
        }
        platform::augment_available_inputs(&mut list);
        list.push("Pure Rust IPC Transport (/tmp/orchestria_audio.sock)".to_string());
        list.sort_by_key(|name| {
            let n = name.to_lowercase();
            if n.contains("orchestria") {
                0
            } else if n.contains("blackhole")
                || n.contains("vb-audio")
                || n.contains("cable")
                || n.contains("voicemeeter")
            {
                1
            } else {
                2
            }
        });
        list
    }

    pub fn available_output_names() -> Vec<String> {
        if platform::is_headless_ci() {
            return vec!["Default Audio Output".to_string()];
        }

        if let Some(sinks) = platform::preferred_platform_outputs() {
            return sinks;
        }

        let host = cpal::default_host();
        let mut list = Vec::new();
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if let Ok(name) = d.name() {
                    let n = name.to_lowercase();
                    // Include ALL real physical output devices (DACs, Headphones, AirPods/BT, Display/HDMI, Speakers)
                    // while excluding virtual loopback/cable endpoints and mics.
                    if !crate::driver::is_virtual_audio_device_name(&name)
                        && !n.contains("stream")
                        && !n.contains("mic")
                        && !list.contains(&name)
                    {
                        list.push(name);
                    }
                }
            }
        }
        list.sort_by_key(|name| score_output_device_name(name));
        list
    }

    pub fn cycle_input_device(&mut self) -> String {
        let inputs = Self::available_input_names();
        if inputs.is_empty() {
            return "No Inputs Found".to_string();
        }
        let current = self.active_input_name();
        let next_idx = inputs
            .iter()
            .position(|n| n == &current)
            .map(|i| (i + 1) % inputs.len())
            .unwrap_or(0);
        let chosen = inputs[next_idx].clone();
        self.selected_input_name = Some(chosen.clone());
        if self.is_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    pub fn cycle_output_device(&mut self) -> String {
        let outputs = Self::available_output_names();
        if outputs.is_empty() {
            return "No Outputs Found".to_string();
        }
        let current = self.active_output_name();
        let next_idx = outputs
            .iter()
            .position(|n| n == &current)
            .map(|i| (i + 1) % outputs.len())
            .unwrap_or(0);
        let chosen = outputs[next_idx].clone();
        self.selected_output_name = Some(chosen.clone());
        self.active_output_label = chosen.clone();
        self.user_pinned_output = true;
        self.known_output_devices = outputs.clone();
        self.probe_worker
            .update_sync(outputs, platform::live_os_default_output_name());
        let new_chip = HardwareChipProfile::detect(Some(&chosen));
        self.update_chip_profile(new_chip);
        if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    /// Selects a specific connected physical output transducer by relative step (`-1` or `+1`)
    /// from the live Connected Output Transducers table without restarting the app.
    pub fn step_output_device(&mut self, delta: isize) -> String {
        let outputs = Self::available_output_names();
        if outputs.is_empty() {
            return "No Outputs Found".to_string();
        }
        let current = self.active_output_name();
        let cur_idx = outputs.iter().position(|n| n == &current).unwrap_or(0) as isize;
        let len = outputs.len() as isize;
        let next_idx = (cur_idx + delta).rem_euclid(len) as usize;
        let chosen = outputs[next_idx].clone();
        self.selected_output_name = Some(chosen.clone());
        self.active_output_label = chosen.clone();
        self.user_pinned_output = true;
        self.known_output_devices = outputs.clone();
        self.probe_worker
            .update_sync(outputs, platform::live_os_default_output_name());
        let new_chip = HardwareChipProfile::detect(Some(&chosen));
        self.update_chip_profile(new_chip);
        if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    /// Directly selects a specific connected output device by name (e.g., from a mouse click).
    pub fn select_output_device_by_name(&mut self, name: &str) -> String {
        let outputs = Self::available_output_names();
        let chosen = if outputs.iter().any(|n| n == name) {
            name.to_string()
        } else if let Some(first) = outputs.first() {
            first.clone()
        } else {
            return "No Outputs Found".to_string();
        };
        self.selected_output_name = Some(chosen.clone());
        self.active_output_label = chosen.clone();
        self.user_pinned_output = true;
        self.known_output_devices = outputs.clone();
        self.probe_worker
            .update_sync(outputs, platform::live_os_default_output_name());
        let new_chip = HardwareChipProfile::detect(Some(&chosen));
        self.update_chip_profile(new_chip);
        if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    pub fn active_input_name(&self) -> String {
        if self.active_capture_backend == CaptureBackendKind::MacOsShmV2 {
            return "Orchestria Audio (Zero-Dot SHM v2)".to_string();
        }
        if let Some(ref name) = self.selected_input_name {
            name.clone()
        } else {
            let (in_dev, _) = self.find_devices();
            in_dev
                .and_then(|d| d.name().ok())
                .unwrap_or_else(|| "Default Input".to_string())
        }
    }

    pub fn active_output_name(&self) -> String {
        if let Some(ref name) = self.selected_output_name {
            let low = name.trim().to_ascii_lowercase();
            let is_generic = low == "pipewire" || low == "default" || low == "pulse";
            if !is_generic {
                let live = Self::available_output_names();
                if live.is_empty() || live.iter().any(|n| n == name) {
                    return name.clone();
                }
            }
        }
        if let Some(resolved) = platform::resolved_output_name(self) {
            return resolved;
        }
        let (_, out_dev) = self.find_devices();
        out_dev
            .and_then(|d| d.name().ok())
            .filter(|n| {
                let low = n.trim().to_ascii_lowercase();
                low != "pipewire" && low != "default" && low != "pulse"
            })
            .or_else(|| Self::available_output_names().into_iter().next())
            .unwrap_or_else(|| "Default Output".to_string())
    }

    /// Re-probes live physical audio outputs across CoreAudio / WASAPI / PipeWire.
    /// Automatically promotes any newly hot-plugged USB DAC/headphones when `!user_pinned_output`,
    /// or recovers cleanly if the previously active device was unplugged. Returns `(active_name, changed)`.
    pub fn rescan_output_devices(&mut self, force_auto_best: bool) -> (String, bool) {
        if platform::is_headless_ci() {
            return (self.active_output_name(), false);
        }

        let outputs = Self::available_output_names();
        if outputs.is_empty() {
            return (self.active_output_name(), false);
        }

        let current = self.active_output_name();
        let selected_missing = self
            .selected_output_name
            .as_ref()
            .map(|sel| !outputs.iter().any(|o| o == sel))
            .unwrap_or(false);

        let newly_added = outputs
            .iter()
            .find(|dev| !self.known_output_devices.iter().any(|prev| prev == *dev))
            .cloned();

        let best = outputs[0].clone();
        let new_target = if selected_missing || force_auto_best {
            if force_auto_best {
                self.user_pinned_output = false;
            }
            Some(best.clone())
        } else if let Some(ref plugged) = newly_added {
            // A brand-new device was just plugged into the system!
            if !self.user_pinned_output
                || score_output_device_name(plugged) <= score_output_device_name(&current)
            {
                self.user_pinned_output = false;
                Some(best.clone())
            } else {
                None
            }
        } else if !self.user_pinned_output && best != current {
            Some(best.clone())
        } else {
            None
        };

        self.known_output_devices = outputs.clone();
        self.probe_worker
            .update_sync(outputs, platform::live_os_default_output_name());

        if let Some(target) = new_target {
            if target != current || selected_missing {
                self.selected_output_name = Some(target.clone());
                self.active_output_label = target.clone();
                let new_chip = HardwareChipProfile::detect(Some(&target));
                self.update_chip_profile(new_chip);
                if self.is_running.load(Ordering::SeqCst)
                    || self.want_running.load(Ordering::SeqCst)
                {
                    let _ = self.restart();
                }
                return (target, true);
            }
        }

        (current, false)
    }

    pub fn physical_output_device_id(&self) -> Option<u32> {
        platform::physical_output_device_id(self)
    }

    pub fn set_iem_exclusive_mode(&mut self) -> Result<String, String> {
        self.test_tone_active.store(false, Ordering::SeqCst);
        self.user_pinned_output = false;

        let outputs = Self::available_output_names();
        if let Some(first) = outputs.first() {
            self.selected_output_name = Some(first.clone());
            self.known_output_devices = outputs.clone();
            let new_chip = HardwareChipProfile::detect(Some(first));
            self.update_chip_profile(new_chip);
        }

        self.restart()?;

        let out_name = self.active_output_name();
        Ok(format!(
            "AUTO-BEST DAC ACTIVE: Pure Rust Engine -> Orchestria EQ -> [{}]",
            out_name
        ))
    }

    /// Discover capture device (virtual loopback/monitor) and real physical output transducer.
    pub fn find_devices(&self) -> (Option<Device>, Option<Device>) {
        if platform::is_headless_ci() {
            return (None, None);
        }

        let host = cpal::default_host();
        let mut in_dev = None;
        let mut out_dev = None;

        // 1. Resolve virtual capture device (microphones strictly forbidden)
        let in_devs: Vec<Device> = host
            .input_devices()
            .map(|iter| iter.collect())
            .unwrap_or_default();
        if let Some(ref target) = self.selected_input_name {
            in_dev = in_devs
                .iter()
                .find(|d| {
                    d.name()
                        .map(|name| !name.to_lowercase().contains("mic") && name == target.as_str())
                        .unwrap_or(false)
                })
                .cloned();
        }
        if in_dev.is_none() {
            for dev in &in_devs {
                if let Ok(name) = dev.name() {
                    let n = name.to_lowercase();
                    let is_virtual = crate::driver::is_virtual_audio_device_name(&name)
                        || n.contains(".monitor");
                    if is_virtual && !n.contains("mic") && n.contains("orchestria") {
                        in_dev = Some(dev.clone());
                        break;
                    }
                }
            }
        }
        if in_dev.is_none() {
            for dev in &in_devs {
                if let Ok(name) = dev.name() {
                    let n = name.to_lowercase();
                    if (n.contains("blackhole")
                        || n.contains("vb-audio")
                        || n.contains("cable")
                        || n.contains("voicemeeter")
                        || n.contains(".monitor"))
                        && !n.contains("mic")
                    {
                        in_dev = Some(dev.clone());
                        break;
                    }
                }
            }
        }

        // 2. Resolve physical output playback device (NEVER select a virtual loopback as physical output)
        let out_devs: Vec<Device> = host
            .output_devices()
            .map(|iter| iter.collect())
            .unwrap_or_default();
        if let Some(ref target) = self.selected_output_name {
            out_dev = out_devs
                .iter()
                .find(|d| {
                    d.name()
                        .map(|n| {
                            n == target.as_str() && !crate::driver::is_virtual_audio_device_name(&n)
                        })
                        .unwrap_or(false)
                })
                .cloned();
            // Strictly honor user-pinned outputs: never silently redirect pinned headphones/DACs
            // to built-in speakers when the pinned device is disconnected.
            if out_dev.is_none() && self.user_pinned_output {
                return (in_dev, None);
            }
        }
        if out_dev.is_none() {
            let mut candidates: Vec<(u8, Device)> = out_devs
                .into_iter()
                .filter_map(|d| {
                    let name = d.name().ok()?;
                    let low = name.to_lowercase();
                    if crate::driver::is_virtual_audio_device_name(&name)
                        || low.contains("stream")
                        || low.contains("mic")
                    {
                        None
                    } else {
                        Some((score_output_device_name(&name), d))
                    }
                })
                .collect();
            candidates.sort_by_key(|(score, _)| *score);
            out_dev = candidates.into_iter().next().map(|(_, d)| d);
        }
        if out_dev.is_none() {
            if let Some(def) = host.default_output_device() {
                if let Ok(name) = def.name() {
                    if !crate::driver::is_virtual_audio_device_name(&name) {
                        out_dev = Some(def);
                    }
                }
            }
        }

        (in_dev, out_dev)
    }

    /// Queries the live OS Default Audio Output name dynamically across macOS, Linux, and Windows.
    pub fn live_os_default_output_name(&self) -> String {
        if let Some(name) = platform::live_os_default_output_name() {
            return name;
        }
        if self.is_input_capture_enabled() {
            "Orchestria Audio".to_string()
        } else {
            self.active_output_name()
        }
    }
}
