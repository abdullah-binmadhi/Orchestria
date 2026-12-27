use super::*;

#[test]
fn test_enhancer_presets_count_and_application() {
    let presets = MasteringPreset::all();
    assert_eq!(
        presets.len(),
        35,
        "Should provide 35 handcrafted audiophile and genre presets"
    );

    let mut enh = AudiophileEnhancer::new(48000.0);
    let gear = AcousticGearProfile::default();
    for preset in &presets {
        enh.apply_preset_with_gear(preset, &gear);
        assert!(!enh.spatial_width.is_nan());
        assert!(!enh.tube_warmth.is_nan());
        assert_eq!(preset.eq_10_band.len(), 10);
        assert!(!preset.name.is_empty());
        assert!(!preset.description.is_empty());
        assert!(!preset.target.is_empty());
        assert!(
            preset.limiter_ceiling_dbfs <= -0.1,
            "Limiter ceiling must protect against inter-sample peaks"
        );
        assert!(
            preset.recommended_headroom_db() >= 0.0,
            "Headroom should always be non-negative"
        );
    }
}

#[test]
fn test_enhancer_spatial_widener() {
    let mut enh = AudiophileEnhancer::new(48000.0);
    enh.spatial_width = 1.5;

    let mut audio = vec![[0.8f32, 0.0f32]; 128]; // Hard panned Left
    enh.process(&mut audio);

    assert_ne!(audio[0][0], audio[0][1]);
    assert!(!audio[0][0].is_nan());
}

#[test]
fn test_enhancer_tube_warmth_saturation() {
    let mut enh = AudiophileEnhancer::new(48000.0);
    enh.tube_warmth = 0.3;

    let mut audio = vec![[1.5f32, 1.5f32]; 128]; // Hot signal
    enh.process(&mut audio);

    assert!(audio[0][0].abs() <= 1.0);
    assert!(!audio[0][0].is_nan());
}

#[test]
fn test_mono_bass_consolidation() {
    let mut enh = AudiophileEnhancer::new(48000.0);
    enh.mono_bass = true;
    enh.mono_bass_freq = 85.0;
    enh.rebuild_filters();

    let mut audio = vec![[1.0f32, -1.0f32]; 256];
    enh.process(&mut audio);

    assert!(
        audio[200][0].abs() < 0.5,
        "Sub-bass out-of-phase energy should be collapsed"
    );
}

#[test]
fn test_tape_emulation_and_transient_shaper() {
    let mut enh = AudiophileEnhancer::new(48000.0);
    enh.tape_emulation = true;
    enh.tape_drive = 1.5;
    enh.transient_shaper = true;
    enh.transient_attack_db = 2.0;
    enh.rebuild_filters();

    let mut audio = vec![[0.5f32, 0.5f32]; 128];
    enh.process(&mut audio);
    assert!(!audio[0][0].is_nan());
    assert!(audio[0][0].abs() <= 1.0);
}

#[test]
fn test_esports_tactical_gaming_preset_and_radar_processing() {
    let presets = MasteringPreset::all();
    let gaming_preset = &presets[20];
    assert_eq!(
        gaming_preset.name,
        "21. Esports Tactical & Low-Latency Gaming"
    );
    assert!(gaming_preset.game_mode);
    assert!(gaming_preset.radar_eq);
    assert!(gaming_preset.spike_shield);
    assert_eq!(gaming_preset.tube_warmth, 0.0);
    assert!(!gaming_preset.tape_emulation);

    let mut enh = AudiophileEnhancer::new(48000.0);
    enh.apply_preset(gaming_preset);
    assert!(enh.game_mode);
    assert!(enh.radar_eq);
    assert!(enh.spike_shield);

    // Process quiet footsteps (should remain uncompressed)
    let mut quiet_audio = vec![[0.05f32, 0.05f32]; 128];
    enh.process(&mut quiet_audio);
    assert!(quiet_audio[0][0] > 0.0);

    // Process massive loud blast (spike shield should clamp below 0.99)
    let mut blast_audio = vec![[2.5f32, -2.5f32]; 128];
    enh.process(&mut blast_audio);
    assert!(blast_audio[0][0] < 1.0);
    assert!(blast_audio[0][1] > -1.0);
}

#[test]
fn test_dac_hardware_flavor_cycling_and_parsing() {
    let f0 = DacHardwareFlavor::StockOemPlus;
    let f1 = f0.cycle_next();
    assert_eq!(f1, DacHardwareFlavor::IfiZenDac);
    let f2 = f1.cycle_next();
    assert_eq!(f2, DacHardwareFlavor::IbassoDcPro);
    let f3 = f2.cycle_next();
    assert_eq!(f3, DacHardwareFlavor::ChordMojo2);
    let f4 = f3.cycle_next();
    assert_eq!(f4, DacHardwareFlavor::SchiitMultibit);
    let f5 = f4.cycle_next();
    assert_eq!(f5, DacHardwareFlavor::StockOemPlus);

    assert_eq!(f0.cycle_prev(), DacHardwareFlavor::SchiitMultibit);

    assert_eq!(
        DacHardwareFlavor::from_str_loose("ifi"),
        Some(DacHardwareFlavor::IfiZenDac)
    );
    assert_eq!(
        DacHardwareFlavor::from_str_loose("chord"),
        Some(DacHardwareFlavor::ChordMojo2)
    );
    assert_eq!(
        DacHardwareFlavor::from_str_loose("ibasso"),
        Some(DacHardwareFlavor::IbassoDcPro)
    );
    assert_eq!(
        DacHardwareFlavor::from_str_loose("schiit"),
        Some(DacHardwareFlavor::SchiitMultibit)
    );
    assert_eq!(
        DacHardwareFlavor::from_str_loose("oem"),
        Some(DacHardwareFlavor::StockOemPlus)
    );
}

#[test]
fn test_dac_mimicker_engine_processing_and_crossfade() {
    let mut engine = DacMimickerEngine::new(48000.0);
    assert_eq!(engine.active_flavor, DacHardwareFlavor::StockOemPlus);

    // Process silence
    let mut audio = vec![[0.0f32, 0.0f32]; 512];
    engine.process(&mut audio);
    for frame in &audio {
        assert_eq!(frame[0], 0.0);
        assert_eq!(frame[1], 0.0);
    }

    // Verify Stock OEM+ is 100% bit-perfect pass-through
    let mut oem_sig = vec![[0.42f32, -0.38f32]; 128];
    engine.set_flavor(DacHardwareFlavor::StockOemPlus);
    engine.process(&mut oem_sig);
    for frame in &oem_sig {
        assert!(
            (frame[0] - 0.42).abs() < 1e-6,
            "Stock OEM+ must be bit-perfect pass-through: got {}",
            frame[0]
        );
        assert!(
            (frame[1] - (-0.38)).abs() < 1e-6,
            "Stock OEM+ must be bit-perfect pass-through: got {}",
            frame[1]
        );
    }

    // Process test signal with each flavor and assert audible variance and stability
    for flavor in DacHardwareFlavor::all() {
        let mut test_engine = DacMimickerEngine::new(48000.0);
        test_engine.set_flavor(*flavor);
        // Pre-warm filters so step response stabilizes
        let mut prewarm = vec![[0.4f32, -0.4f32]; 512];
        test_engine.process(&mut prewarm);

        let mut test_sig = vec![[0.5f32, -0.5f32]; 256];
        test_engine.process(&mut test_sig);
        for frame in &test_sig {
            assert!(!frame[0].is_nan());
            assert!(!frame[1].is_nan());
            assert!(frame[0].abs() <= 1.0);
            assert!(frame[1].abs() <= 1.0);
        }

        // Assert that non-stock flavors produce noticeably altered output from the 0.5 flat input
        if *flavor != DacHardwareFlavor::StockOemPlus {
            let last = test_sig.last().unwrap();
            let diff_l = (last[0] - 0.5).abs();
            assert!(
                diff_l > 0.001,
                "Flavor {:?} must produce distinct audible modification: diff={}",
                flavor,
                diff_l
            );
        }
    }

    // Test smooth crossfade without glitches or NaN
    engine.set_flavor(DacHardwareFlavor::IfiZenDac);
    let mut sweep = vec![[0.3f32, 0.3f32]; 1024];
    engine.process(&mut sweep);
    for frame in &sweep {
        assert!(!frame[0].is_nan());
        assert!(!frame[1].is_nan());
    }
}

#[test]
fn test_speaker_and_bookshelf_acoustic_adaptations() {
    let mut enh = AudiophileEnhancer::new(48000.0);
    let preset = MasteringPreset::default();

    // 1. Built-in Laptop Speakers
    let laptop_gear = AcousticGearProfile::default_builtin_speakers("MacBook Air");
    enh.apply_preset_with_gear(&preset, &laptop_gear);
    assert!(
        enh.spatial_width >= 1.30,
        "Laptop speakers should expand spatial width for narrow stereo chassis: got {}",
        enh.spatial_width
    );
    assert_eq!(
        enh.crossfeed,
        CrossfeedMode::Off,
        "Laptop speakers should disable headphone crossfeed"
    );
    assert!(
        enh.subsonic_filter,
        "Laptop speakers should engage subsonic protection filter"
    );
    assert_eq!(
        enh.subsonic_freq, 45.0,
        "Subsonic high-pass should be tuned to 45Hz for micro-woofers"
    );
    assert!(!enh.mono_bass, "Laptop speakers should not clamp mono bass");

    // 2. Desktop Bookshelf Speakers
    let bookshelf_gear = AcousticGearProfile::default_bookshelf_speakers();
    enh.apply_preset_with_gear(&preset, &bookshelf_gear);
    assert!(
        enh.spatial_width <= 1.25,
        "Bookshelf monitors should maintain true nearfield imaging: got {}",
        enh.spatial_width
    );
    assert_eq!(
        enh.crossfeed,
        CrossfeedMode::Off,
        "Bookshelf speakers should disable headphone crossfeed"
    );
    assert!(
        enh.subsonic_filter,
        "Bookshelf speakers should engage subsonic filter"
    );
    assert_eq!(
        enh.subsonic_freq, 35.0,
        "Subsonic high-pass should be 35Hz for desktop monitors"
    );
    assert!(
        !enh.mono_bass,
        "Bookshelf monitors should preserve stereo bass"
    );

    // 3. Contrast with IEM (KATO style)
    let iem_gear = AcousticGearProfile {
        id: "moondrop_kato".to_string(),
        name: "Moondrop KATO".to_string(),
        form_factor: GearFormFactor::InEar,
        enclosure: GearEnclosure::ClosedBack,
        drivers: [true, false, false, false, false, false],
        coupling: GearCoupling::Silicone,
        tonal_balance: GearTonalBalance::AnalyticalBright,
        source_amp: GearSourceAmp::DesktopSolidState,
        speaker_placement: SpeakerPlacement::default(),
        speaker_target: SpeakerCalibrationTarget::default(),
        linked_device: None,
    };
    enh.apply_preset_with_gear(&preset, &iem_gear);
    assert!(
        enh.spatial_width <= 1.25,
        "IEM must cap spatial width <= 1.25: got {}",
        enh.spatial_width
    );
    assert!(enh.mono_bass, "IEM must enforce mono bass");
    assert!(
        enh.mono_bass_freq >= 85.0,
        "IEM mono bass frequency must be at least 85Hz"
    );
    assert!(enh.deesser_enabled, "IEM should engage de-esser");
}

#[test]
fn test_dynamic_speaker_placement_and_target_dsp_adaptations() {
    let mut enh = AudiophileEnhancer::new(48000.0);
    let preset = MasteringPreset::all()[0].clone();

    // 1. Laptop on elevated stand with spatial expansion target
    let mut laptop_gear = AcousticGearProfile::default_builtin_speakers("MacBook Pro");
    laptop_gear.speaker_placement = SpeakerPlacement::ElevatedStand;
    laptop_gear.speaker_target = SpeakerCalibrationTarget::SpatialExpansion;
    enh.apply_preset_with_gear(&preset, &laptop_gear);
    assert!(
        enh.spatial_width >= 1.20,
        "Elevated stand + spatial expansion should widen stage: got {}",
        enh.spatial_width
    );
    assert_eq!(enh.crossfeed, CrossfeedMode::Off);

    // 2. Laptop on desk with vocal clarity target
    laptop_gear.speaker_placement = SpeakerPlacement::DeskSurface;
    laptop_gear.speaker_target = SpeakerCalibrationTarget::VocalClarity;
    enh.apply_preset_with_gear(&preset, &laptop_gear);
    assert!(
        enh.deharsh_enabled,
        "Vocal clarity target should engage deharsh filter to tame boxiness"
    );
    assert!(
        enh.air_clarity_db >= 1.0,
        "Vocal clarity should lift upper speech presence"
    );

    // 3. Laptop with bass protection target
    laptop_gear.speaker_target = SpeakerCalibrationTarget::BassProtection;
    enh.apply_preset_with_gear(&preset, &laptop_gear);
    assert_eq!(
        enh.subsonic_freq, 52.0,
        "Bass protection target must engage tighter 52Hz subsonic guard"
    );

    // 4. Bookshelf speakers: rear ported close to wall corner
    let mut bookshelf = AcousticGearProfile::default_bookshelf_speakers();
    bookshelf.enclosure = GearEnclosure::PortedRear;
    bookshelf.speaker_placement = SpeakerPlacement::NearWallCorner;
    enh.apply_preset_with_gear(&preset, &bookshelf);
    assert_eq!(enh.crossfeed, CrossfeedMode::Off);

    // 5. Over-Ear with Velour pads
    let mut overear = AcousticGearProfile::default();
    overear.form_factor = GearFormFactor::OverEar;
    overear.coupling = GearCoupling::VelourPads;
    let baseline_bass = preset.bass_punch_db;
    enh.apply_preset_with_gear(&preset, &overear);
    assert!(
        enh.bass_punch_db >= baseline_bass,
        "Velour pads should gently compensate for porous seal"
    );
}

#[test]
fn test_every_form_factor_and_tonal_balance_produces_finite_safe_output() {
    let preset = MasteringPreset::all()[0].clone();
    let form_factors = [
        GearFormFactor::OverEar,
        GearFormFactor::OnEar,
        GearFormFactor::InEar,
        GearFormFactor::Earbuds,
        GearFormFactor::BoneConduction,
        GearFormFactor::BuiltinLaptopSpeakers,
        GearFormFactor::DesktopBookshelfSpeakers,
    ];
    let balances = [
        GearTonalBalance::NeutralStudio,
        GearTonalBalance::AnalyticalBright,
        GearTonalBalance::DarkWarm,
        GearTonalBalance::BassHeavy,
        GearTonalBalance::WeakBassThin,
        GearTonalBalance::VShaped,
    ];

    for ff in form_factors {
        for tb in balances {
            let mut gear = AcousticGearProfile::default();
            gear.form_factor = ff;
            gear.tonal_balance = tb;
            gear.enclosure = if ff == GearFormFactor::OverEar {
                GearEnclosure::ClosedBack
            } else {
                GearEnclosure::OpenBack
            };

            let mut enh = AudiophileEnhancer::new(48000.0);
            enh.apply_preset_with_gear(&preset, &gear);
            let mut buf: Vec<[f32; 2]> = (0..256)
                .map(|i| {
                    let t = i as f32 / 48000.0;
                    let s = 0.25 * (2.0 * std::f32::consts::PI * 220.0 * t).sin();
                    [s, s]
                })
                .collect();
            enh.process(&mut buf);
            for &[ol, or] in &buf {
                assert!(
                    ol.is_finite() && or.is_finite(),
                    "Non-finite output for {:?}/{:?}",
                    ff,
                    tb
                );
                assert!(
                    ol.abs() <= 1.2 && or.abs() <= 1.2,
                    "Runaway output for {:?}/{:?}: ({}, {})",
                    ff,
                    tb,
                    ol,
                    or
                );
            }
            assert!(!gear.dsp_effect_summary().is_empty());
        }
    }

    // Confirm distinct DSP parameters for Earbuds, WeakBassThin, and VShaped vs Neutral
    let mut neutral = AcousticGearProfile::default();
    neutral.form_factor = GearFormFactor::OverEar;
    neutral.tonal_balance = GearTonalBalance::NeutralStudio;
    let mut enh_n = AudiophileEnhancer::new(48000.0);
    enh_n.apply_preset_with_gear(&preset, &neutral);

    let mut earbuds = neutral.clone();
    earbuds.form_factor = GearFormFactor::Earbuds;
    let mut enh_e = AudiophileEnhancer::new(48000.0);
    enh_e.apply_preset_with_gear(&preset, &earbuds);
    assert!(enh_e.bass_punch_db > enh_n.bass_punch_db);

    let mut thin = neutral.clone();
    thin.tonal_balance = GearTonalBalance::WeakBassThin;
    let mut enh_t = AudiophileEnhancer::new(48000.0);
    enh_t.apply_preset_with_gear(&preset, &thin);
    assert!(enh_t.bass_punch_db > enh_n.bass_punch_db);

    let mut vshaped = neutral;
    vshaped.tonal_balance = GearTonalBalance::VShaped;
    let mut enh_v = AudiophileEnhancer::new(48000.0);
    enh_v.apply_preset_with_gear(&preset, &vshaped);
    assert!(enh_v.deharsh_enabled);
    assert!(enh_v.air_clarity_db > enh_n.air_clarity_db);
}
