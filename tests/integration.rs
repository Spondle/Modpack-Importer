use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use clap::Parser;
use image::{ImageFormat, RgbImage};
use modpack_importer::cli::{run_interactive_with, Cli, Commands};
use modpack_importer::curseforge::{discover_instances, load_instance, parse_loader};
use modpack_importer::icons::{image_bytes_to_data_uri, resolve_instance_icon, ICON_SIZE};
use modpack_importer::launcher::{
    build_java_args, is_minecraft_launcher_running_with, load_state, make_profile_key,
    parse_ram_arg, read_launcher_profiles, upsert_profile, write_launcher_profiles, IconUpdate,
};
use modpack_importer::loaders::{
    build_installer_urls, expected_version_ids, install_loader_with, CmdOutput, DownloadError,
};
use modpack_importer::models::{
    CurseForgeInstance, ImportMode, ImportOptions, LoaderType, ModLoaderInfo,
};
use modpack_importer::paths::{
    detect_curseforge_instances_dir_for, detect_minecraft_dir_for, find_java_executable_with,
    safe_folder_name, TargetOs,
};
use modpack_importer::sync::{
    copy_instance_files, has_pending_update, import_instance_with, remove_imported_profile_with,
    sync_profiles_with,
};
use serde_json::json;
use std::cell::RefCell;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn make_image_bytes(w: u32, h: u32, fmt: ImageFormat) -> Vec<u8> {
    let img = RgbImage::from_pixel(w, h, image::Rgb([40, 140, 220]));
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), fmt).unwrap();
    buf
}

fn create_cf_pack(
    root: &Path,
    name: &str,
    mc_version: &str,
    loader_type: i64,
    loader_name: &str,
    loader_version: &str,
    memory_mb: u32,
    file_id: i64,
    mods: &[&str],
) -> PathBuf {
    let pack_dir = root.join(name);
    fs::create_dir_all(pack_dir.join("mods")).unwrap();
    fs::create_dir_all(pack_dir.join("config")).unwrap();
    for m in mods {
        fs::write(pack_dir.join("mods").join(m), "moddata").unwrap();
    }
    fs::write(pack_dir.join("config").join("pack.toml"), "v = 1\n").unwrap();

    let manifest = json!({
        "name": name,
        "gameVersion": mc_version,
        "baseModLoader": {
            "name": loader_name,
            "type": loader_type,
            "forgeVersion": loader_version,
            "minecraftVersion": mc_version
        },
        "overrideMemory": true,
        "allocatedMemory": memory_mb,
        "installedModpack": {
            "addonID": 12345,
            "thumbnailUrl": "https://example.com/icon.png",
            "installedFile": {
                "id": file_id,
                "displayName": format!("{name}.zip")
            }
        }
    });
    fs::write(
        pack_dir.join("minecraftinstance.json"),
        serde_json::to_string(&manifest).unwrap(),
    )
    .unwrap();
    pack_dir
}

// ---------- paths ----------

#[test]
fn test_detect_minecraft_dir_all_oses() {
    let tmp = tempdir().unwrap();
    let home = tmp.path();
    let appdata = home.join("AppData").join("Roaming");

    assert_eq!(
        detect_minecraft_dir_for(None, TargetOs::Windows, Some(&appdata), home),
        appdata.join(".minecraft")
    );
    assert_eq!(
        detect_minecraft_dir_for(None, TargetOs::Windows, None, home),
        home.join("AppData").join("Roaming").join(".minecraft")
    );
    assert_eq!(
        detect_minecraft_dir_for(None, TargetOs::MacOs, None, home),
        home.join("Library")
            .join("Application Support")
            .join("minecraft")
    );

    let flatpak = home
        .join(".var")
        .join("app")
        .join("com.mojang.Minecraft")
        .join(".minecraft");
    fs::create_dir_all(&flatpak).unwrap();
    assert_eq!(
        detect_minecraft_dir_for(None, TargetOs::Linux, None, home),
        flatpak
    );

    let native = home.join(".minecraft");
    fs::create_dir_all(&native).unwrap();
    assert_eq!(
        detect_minecraft_dir_for(None, TargetOs::Linux, None, home),
        native
    );

    let custom = home.join("custom_mc");
    fs::create_dir_all(&custom).unwrap();
    assert_eq!(
        detect_minecraft_dir_for(Some(&custom), TargetOs::Linux, None, home),
        fs::canonicalize(&custom).unwrap()
    );
}

#[test]
fn test_detect_curseforge_dir_override_and_os() {
    let tmp = tempdir().unwrap();
    let cf_root = tmp.path().join("curseforge");
    let instances = cf_root.join("minecraft").join("Instances");
    fs::create_dir_all(&instances).unwrap();
    let canonical = fs::canonicalize(&instances).unwrap();

    assert_eq!(
        detect_curseforge_instances_dir_for(Some(&cf_root), TargetOs::Linux, None, tmp.path()),
        canonical
    );
    assert_eq!(
        detect_curseforge_instances_dir_for(
            Some(&cf_root.join("minecraft")),
            TargetOs::Linux,
            None,
            tmp.path()
        ),
        canonical
    );
    assert_eq!(
        detect_curseforge_instances_dir_for(Some(&instances), TargetOs::Linux, None, tmp.path()),
        canonical
    );

    let os_tmp = tempdir().unwrap();
    let docs_inst = os_tmp
        .path()
        .join("Documents")
        .join("curseforge")
        .join("minecraft")
        .join("Instances");
    fs::create_dir_all(&docs_inst).unwrap();
    assert_eq!(
        detect_curseforge_instances_dir_for(None, TargetOs::Windows, None, os_tmp.path()),
        docs_inst
    );
    assert_eq!(
        detect_curseforge_instances_dir_for(None, TargetOs::MacOs, None, os_tmp.path()),
        docs_inst
    );
    assert_eq!(
        detect_curseforge_instances_dir_for(None, TargetOs::Linux, None, os_tmp.path()),
        docs_inst
    );
}

#[test]
fn test_find_java_runtime_preferences() {
    let tmp = tempdir().unwrap();
    assert_eq!(
        find_java_executable_with(
            Some(tmp.path()),
            None,
            TargetOs::Linux,
            Some(PathBuf::from("/usr/bin/java"))
        ),
        Some(PathBuf::from("/usr/bin/java"))
    );

    let mc_dir = tmp.path().join(".minecraft");
    let older = mc_dir.join("runtime/jre-legacy/linux/jre-legacy/bin/java");
    let newer = mc_dir.join("runtime/java-runtime-delta/linux/java-runtime-delta/bin/java");
    fs::create_dir_all(older.parent().unwrap()).unwrap();
    fs::create_dir_all(newer.parent().unwrap()).unwrap();
    fs::write(&older, "").unwrap();
    fs::write(&newer, "").unwrap();

    assert_eq!(
        find_java_executable_with(Some(&mc_dir), None, TargetOs::Linux, None),
        Some(newer)
    );

    let cf_instances = tmp.path().join("curseforge/minecraft/Instances");
    fs::create_dir_all(&cf_instances).unwrap();
    let cf_java = tmp
        .path()
        .join("curseforge/minecraft/Install/runtime/java-runtime-gamma/windows-x64/java-runtime-gamma/bin/java.exe");
    fs::create_dir_all(cf_java.parent().unwrap()).unwrap();
    fs::write(&cf_java, "").unwrap();

    assert_eq!(
        find_java_executable_with(None, Some(&cf_instances), TargetOs::Windows, None),
        Some(cf_java)
    );
}

#[test]
fn test_safe_folder_name() {
    assert_eq!(safe_folder_name(r#"My: Pack / v1.0*?<>|""#), "My Pack v1.0");
    assert_eq!(safe_folder_name("  trailing...  "), "trailing");
    assert_eq!(safe_folder_name(":::"), "modpack");
}

// ---------- curseforge ----------

#[test]
fn test_parse_loader_all_types_and_neoforge_priority() {
    let forge_val = json!({"name": "forge-47.3.0", "type": 1, "forgeVersion": "47.3.0"});
    let forge = parse_loader(Some(&forge_val), "1.20.1").unwrap();
    assert_eq!(forge.loader_type, LoaderType::Forge);
    assert_eq!(forge.version, "47.3.0");

    let nf_val = json!({"name": "neoforge-21.1.72", "type": 6, "forgeVersion": "21.1.72"});
    let nf = parse_loader(Some(&nf_val), "1.21.1").unwrap();
    assert_eq!(nf.loader_type, LoaderType::NeoForge);
    assert_eq!(nf.version, "21.1.72");

    let nf_legacy_val = json!({"name": "neoforge-47.1.106"});
    let nf_legacy = parse_loader(Some(&nf_legacy_val), "1.20.1").unwrap();
    assert_eq!(nf_legacy.loader_type, LoaderType::NeoForge);
    assert_eq!(nf_legacy.version, "47.1.106");

    let fabric_val = json!({"name": "fabric-0.16.5-1.21.1", "type": 4});
    let fabric = parse_loader(Some(&fabric_val), "1.21.1").unwrap();
    assert_eq!(fabric.loader_type, LoaderType::Fabric);
    assert_eq!(fabric.version, "0.16.5-1.21.1");

    let quilt_val = json!({"name": "quilt-0.26.4", "type": 5, "forgeVersion": "0.26.4"});
    let quilt = parse_loader(Some(&quilt_val), "1.21").unwrap();
    assert_eq!(quilt.loader_type, LoaderType::Quilt);
    assert_eq!(quilt.version, "0.26.4");

    let vanilla = parse_loader(None, "1.21.4").unwrap();
    assert_eq!(vanilla.loader_type, LoaderType::Vanilla);
    assert_eq!(vanilla.mc_version, "1.21.4");

    let unsupported = json!({"name": "liteloader-1.12.2", "type": 3});
    assert!(parse_loader(Some(&unsupported), "1.12.2").is_err());
}

#[test]
fn test_load_instance_bom_override_memory_and_discover() {
    let tmp = tempdir().unwrap();
    let alpha = tmp.path().join("Alpha");
    fs::create_dir_all(&alpha).unwrap();
    let bom_json = format!(
        "\u{feff}{}",
        json!({
            "name": "Alpha Pack",
            "gameVersion": "1.20.1",
            "baseModLoader": null,
            "overrideMemory": false,
            "allocatedMemory": 6144,
            "profileImagePath": "icon.png"
        })
    );
    fs::write(alpha.join("minecraftinstance.json"), bom_json).unwrap();

    let inst = load_instance(&alpha).unwrap();
    assert_eq!(inst.name, "Alpha Pack");
    assert_eq!(inst.allocated_memory_mb, None);
    assert_eq!(
        inst.profile_image_path,
        Some(fs::canonicalize(&alpha).unwrap().join("icon.png"))
    );

    let zeta = tmp.path().join("Zeta");
    fs::create_dir_all(&zeta).unwrap();
    fs::write(
        zeta.join("minecraftinstance.json"),
        json!({"name": "Zeta Pack", "gameVersion": "1.21.1"}).to_string(),
    )
    .unwrap();

    let corrupt = tmp.path().join("Corrupt");
    fs::create_dir_all(&corrupt).unwrap();
    fs::write(corrupt.join("minecraftinstance.json"), "{bad json").unwrap();

    let found = discover_instances(tmp.path());
    let names: Vec<String> = found.into_iter().map(|i| i.name).collect();
    assert_eq!(names, vec!["Alpha Pack", "Zeta Pack"]);
}

// ---------- icons ----------

#[test]
fn test_icon_resizing_and_resolution_priority() {
    let raw_jpeg = make_image_bytes(400, 200, ImageFormat::Jpeg);
    let uri = image_bytes_to_data_uri(&raw_jpeg).unwrap();
    assert!(uri.starts_with("data:image/png;base64,"));
    let png_bytes = BASE64_STANDARD
        .decode(uri.strip_prefix("data:image/png;base64,").unwrap())
        .unwrap();
    let decoded = image::load_from_memory(&png_bytes).unwrap();
    assert_eq!(decoded.width(), ICON_SIZE);
    assert_eq!(decoded.height(), ICON_SIZE);

    let tmp = tempdir().unwrap();
    let custom = tmp.path().join("custom.png");
    let local = tmp.path().join("local.png");
    fs::write(&custom, make_image_bytes(64, 64, ImageFormat::Png)).unwrap();
    fs::write(&local, make_image_bytes(64, 64, ImageFormat::Png)).unwrap();

    let inst = CurseForgeInstance {
        name: "TestPack".into(),
        instance_dir: tmp.path().to_path_buf(),
        mc_version: "1.21.1".into(),
        loader: ModLoaderInfo {
            loader_type: LoaderType::Fabric,
            version: "0.16.5".into(),
            mc_version: "1.21.1".into(),
            raw_name: String::new(),
        },
        allocated_memory_mb: None,
        thumbnail_url: Some("https://example.com/icon.jpg".into()),
        profile_image_path: Some(local),
        pack_id: None,
        pack_file_id: None,
        pack_version_name: None,
    };

    let (u1, w1) = resolve_instance_icon(&inst, Some(&custom), &|_| {
        panic!("downloader should not be called when custom icon provided")
    })
    .unwrap();
    assert!(u1.unwrap().starts_with("data:image/png;base64,"));
    assert!(w1.is_none());

    assert!(resolve_instance_icon(&inst, Some(&tmp.path().join("missing.png")), &|_| {
        Err("no".into())
    })
    .is_err());

    let inst_remote = CurseForgeInstance {
        profile_image_path: None,
        ..inst
    };
    let (u2, w2) = resolve_instance_icon(&inst_remote, None, &|_| Err("offline".into())).unwrap();
    assert!(u2.is_none());
    assert!(w2.unwrap().contains("offline"));
}

// ---------- loaders ----------

#[test]
fn test_loader_skip_meta_json_and_urls() {
    let tmp = tempdir().unwrap();
    let fabric = ModLoaderInfo {
        loader_type: LoaderType::Fabric,
        version: "0.16.5".into(),
        mc_version: "1.21.1".into(),
        raw_name: String::new(),
    };
    let vid = expected_version_ids(&fabric)[0].clone();
    let vdir = tmp.path().join("versions").join(&vid);
    fs::create_dir_all(&vdir).unwrap();
    fs::write(vdir.join(format!("{vid}.json")), r#"{"id":"ok"}"#).unwrap();

    let (found, installed) = install_loader_with(
        tmp.path(),
        &fabric,
        None,
        false,
        false,
        &|_| panic!("must not download"),
        &|_, _, _| panic!("must not run"),
    )
    .unwrap();
    assert_eq!(found, vid);
    assert!(!installed);

    let quilt = ModLoaderInfo {
        loader_type: LoaderType::Quilt,
        version: "0.26.4".into(),
        mc_version: "1.21".into(),
        raw_name: String::new(),
    };
    let (qvid, qinst) = install_loader_with(
        tmp.path(),
        &quilt,
        None,
        false,
        false,
        &|_| {
            Ok(json!({"id": "quilt-loader-0.26.4-1.21", "inheritsFrom": "1.21"})
                .to_string()
                .into_bytes())
        },
        &|_, _, _| panic!("must not run"),
    )
    .unwrap();
    assert_eq!(qvid, "quilt-loader-0.26.4-1.21");
    assert!(qinst);
    assert!(tmp
        .path()
        .join("versions/quilt-loader-0.26.4-1.21/quilt-loader-0.26.4-1.21.json")
        .is_file());

    let nf_std = build_installer_urls(&ModLoaderInfo {
        loader_type: LoaderType::NeoForge,
        version: "21.1.72".into(),
        mc_version: "1.21.1".into(),
        raw_name: String::new(),
    });
    assert_eq!(
        nf_std,
        vec!["https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.72/neoforge-21.1.72-installer.jar"]
    );

    let nf_legacy = build_installer_urls(&ModLoaderInfo {
        loader_type: LoaderType::NeoForge,
        version: "47.1.106".into(),
        mc_version: "1.20.1".into(),
        raw_name: String::new(),
    });
    assert!(nf_legacy[0].contains("net/neoforged/forge/1.20.1-47.1.106"));
    assert!(nf_legacy[1].contains("net/neoforged/neoforge/47.1.106"));
}

#[test]
fn test_neoforge_stray_cleanup_and_forge_fallbacks() {
    let tmp = tempdir().unwrap();
    let mc = tmp.path().join(".minecraft");
    let nf = ModLoaderInfo {
        loader_type: LoaderType::NeoForge,
        version: "21.1.72".into(),
        mc_version: "1.21.1".into(),
        raw_name: String::new(),
    };
    let flags_seen = RefCell::new(Vec::new());
    let (vid, installed) = install_loader_with(
        &mc,
        &nf,
        Some(Path::new("/usr/bin/java")),
        false,
        false,
        &|_| Ok(b"FAKEJAR".to_vec()),
        &|_, args, _| {
            assert!(mc.join("launcher_profiles.json").is_file());
            flags_seen.borrow_mut().push(args[2].clone());
            let vdir = mc.join("versions/neoforge-21.1.72");
            fs::create_dir_all(&vdir).unwrap();
            fs::write(vdir.join("neoforge-21.1.72.json"), r#"{"id":"neoforge-21.1.72"}"#).unwrap();
            let mut data = read_launcher_profiles(&mc).unwrap();
            data["profiles"]["NeoForge"] = json!({"name": "NeoForge"});
            write_launcher_profiles(&mc, &data).unwrap();
            Ok(CmdOutput {
                status_code: 0,
                stdout: "ok".into(),
                stderr: String::new(),
            })
        },
    )
    .unwrap();
    assert_eq!(vid, "neoforge-21.1.72");
    assert!(installed);
    assert_eq!(flags_seen.borrow()[0], "--install-client");
    assert!(read_launcher_profiles(&mc).unwrap()["profiles"]
        .get("NeoForge")
        .is_none());

    // Pre-existing forge profile preserved + 404 fallback + GUI interactive fallback
    let mc2 = tmp.path().join(".minecraft2");
    write_launcher_profiles(
        &mc2,
        &json!({"profiles": {"forge": {"name": "Keep Me"}}, "settings": {}, "version": 3}),
    )
    .unwrap();
    let forge = ModLoaderInfo {
        loader_type: LoaderType::Forge,
        version: "14.23.5.2860".into(),
        mc_version: "1.12.2".into(),
        raw_name: String::new(),
    };
    let tries = RefCell::new(0usize);
    let err = install_loader_with(
        &mc2,
        &forge,
        Some(Path::new("/usr/bin/java")),
        false,
        false,
        &|_| {
            *tries.borrow_mut() += 1;
            if *tries.borrow() == 1 {
                Err(DownloadError {
                    status: Some(404),
                    message: "not found".into(),
                })
            } else {
                Ok(b"FAKEJAR".to_vec())
            }
        },
        &|_, _, _| {
            Ok(CmdOutput {
                status_code: 1,
                stdout: String::new(),
                stderr: "No GUI".into(),
            })
        },
    );
    assert!(err.is_err());
    assert_eq!(*tries.borrow(), 2);

    let gui_calls = RefCell::new(0usize);
    let (fvid, finst) = install_loader_with(
        &mc2,
        &forge,
        Some(Path::new("/usr/bin/java")),
        true,
        false,
        &|_| Ok(b"FAKEJAR".to_vec()),
        &|_, args, _| {
            *gui_calls.borrow_mut() += 1;
            if args.iter().any(|a| a == "--installClient") {
                Ok(CmdOutput {
                    status_code: 1,
                    stdout: String::new(),
                    stderr: "headless unsupported".into(),
                })
            } else {
                let vdir = mc2.join("versions/1.12.2-forge-14.23.5.2860");
                fs::create_dir_all(&vdir).unwrap();
                fs::write(vdir.join("1.12.2-forge-14.23.5.2860.json"), "{}").unwrap();
                Ok(CmdOutput {
                    status_code: 0,
                    stdout: String::new(),
                    stderr: String::new(),
                })
            }
        },
    )
    .unwrap();
    assert_eq!(fvid, "1.12.2-forge-14.23.5.2860");
    assert!(finst);
    assert_eq!(*gui_calls.borrow(), 2);
    assert!(read_launcher_profiles(&mc2).unwrap()["profiles"]
        .get("forge")
        .is_some());
}

#[test]
fn test_dry_run_and_vanilla_loader() {
    let tmp = tempdir().unwrap();
    let fabric = ModLoaderInfo {
        loader_type: LoaderType::Fabric,
        version: "0.16.5".into(),
        mc_version: "1.21.1".into(),
        raw_name: String::new(),
    };
    let (vid, inst) = install_loader_with(
        tmp.path(),
        &fabric,
        None,
        false,
        true,
        &|_| panic!("no download"),
        &|_, _, _| panic!("no run"),
    )
    .unwrap();
    assert_eq!(vid, "fabric-loader-0.16.5-1.21.1");
    assert!(inst);
    assert!(!tmp.path().join("versions").exists());

    let vanilla = ModLoaderInfo {
        loader_type: LoaderType::Vanilla,
        version: String::new(),
        mc_version: "1.21.4".into(),
        raw_name: String::new(),
    };
    let (vv, vi) = install_loader_with(
        tmp.path(),
        &vanilla,
        None,
        false,
        false,
        &|_| panic!("no download"),
        &|_, _, _| panic!("no run"),
    )
    .unwrap();
    assert_eq!(vv, "1.21.4");
    assert!(!vi);
}

// ---------- launcher ----------

#[test]
fn test_ram_parsing_keys_backup_and_running_check() {
    assert_eq!(parse_ram_arg("6G").unwrap(), 6144);
    assert_eq!(parse_ram_arg("6gb").unwrap(), 6144);
    assert_eq!(parse_ram_arg("4.5G").unwrap(), 4608);
    assert_eq!(parse_ram_arg("6144M").unwrap(), 6144);
    assert_eq!(parse_ram_arg("6144MB").unwrap(), 6144);
    assert_eq!(parse_ram_arg("4096").unwrap(), 4096);
    for bad in ["", "abc", "256M", "0.2G", "-4G"] {
        assert!(parse_ram_arg(bad).is_err(), "expected error for {bad:?}");
    }

    let tmp = tempdir().unwrap();
    let k1 = make_profile_key("All the Mods 10!", &tmp.path().join("ATM10"));
    let k2 = make_profile_key("All the Mods 10!", &tmp.path().join("ATM10"));
    let k3 = make_profile_key("All the Mods 10!", &tmp.path().join("ATM10-copy"));
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);
    assert!(k1.starts_with("cf_all_the_mods_10_"));

    let orig = json!({
        "profiles": {
            "vanilla_keep": {"name": "Latest Release", "type": "latest-release"}
        },
        "settings": {"crashAssistance": true},
        "version": 3
    });
    fs::write(
        tmp.path().join("launcher_profiles.json"),
        serde_json::to_string(&orig).unwrap(),
    )
    .unwrap();

    upsert_profile(
        tmp.path(),
        &k1,
        "ATM10",
        "neoforge-21.1.72",
        &tmp.path().join("inst"),
        6144,
        IconUpdate::Set("data:image/png;base64,AAAA"),
    )
    .unwrap();
    assert!(tmp.path().join("launcher_profiles.json.bak").is_file());
    let data = read_launcher_profiles(tmp.path()).unwrap();
    assert!(data["profiles"].get("vanilla_keep").is_some());
    assert_eq!(data["profiles"][&k1]["javaArgs"], build_java_args(6144));
    assert_eq!(
        data["profiles"][&k1]["icon"],
        "data:image/png;base64,AAAA"
    );
    let created = data["profiles"][&k1]["created"].clone();

    upsert_profile(
        tmp.path(),
        &k1,
        "ATM10",
        "neoforge-21.1.80",
        &tmp.path().join("inst"),
        6144,
        IconUpdate::Keep,
    )
    .unwrap();
    let kept = read_launcher_profiles(tmp.path()).unwrap();
    assert_eq!(
        kept["profiles"][&k1]["icon"],
        "data:image/png;base64,AAAA"
    );

    upsert_profile(
        tmp.path(),
        &k1,
        "ATM10",
        "neoforge-21.1.95",
        &tmp.path().join("inst"),
        8192,
        IconUpdate::Remove,
    )
    .unwrap();
    let data2 = read_launcher_profiles(tmp.path()).unwrap();
    assert_eq!(data2["profiles"][&k1]["created"], created);
    assert!(data2["profiles"][&k1].get("icon").is_none());

    assert!(is_minecraft_launcher_running_with(TargetOs::Windows, &|_, _| {
        Some("\"MinecraftLauncher.exe\",\"1234\",\"Console\",\"1\",\"50K\"\n".into())
    }));
    assert!(!is_minecraft_launcher_running_with(TargetOs::Windows, &|_, _| {
        Some("\"explorer.exe\",\"100\",\"Console\",\"1\",\"20K\"\n".into())
    }));
    assert!(is_minecraft_launcher_running_with(TargetOs::Linux, &|_, _| {
        Some("bash\nminecraft-launcher\n".into())
    }));
    assert!(!is_minecraft_launcher_running_with(TargetOs::Linux, &|_, _| {
        Some("bash\ncf-import\n".into())
    }));
}

// ---------- sync ----------

#[test]
fn test_link_import_and_sync_loader_upgrade() {
    let tmp = tempdir().unwrap();
    let cf = tmp.path().join("cf");
    let mc = tmp.path().join(".minecraft");
    let pack = create_cf_pack(
        &cf,
        "My Pack",
        "1.21.1",
        6,
        "neoforge-21.1.70",
        "21.1.70",
        6144,
        1001,
        &["sodium-1.0.jar"],
    );
    let inst = load_instance(&pack).unwrap();

    let installed = RefCell::new(Vec::new());
    let loader_fn = |_: &Path, l: &ModLoaderInfo, _: Option<&Path>, _: bool, _: bool| {
        let vid = format!("neoforge-{}", l.version);
        installed.borrow_mut().push(vid.clone());
        Ok((vid, true))
    };
    let icon_fn = |_: &CurseForgeInstance, _: Option<&Path>| {
        Ok((Some("data:image/png;base64,ICON".into()), None))
    };

    let res = import_instance_with(
        &inst,
        &mc,
        &ImportOptions {
            mode: ImportMode::Link,
            enable_icon: true,
            ..Default::default()
        },
        None,
        &loader_fn,
        &icon_fn,
        &|| false,
    )
    .unwrap();
    assert_eq!(res.version_id, "neoforge-21.1.70");
    assert!(res.icon_applied);

    create_cf_pack(
        &cf,
        "My Pack",
        "1.21.1",
        6,
        "neoforge-21.1.95",
        "21.1.95",
        6144,
        1002,
        &["sodium-2.0.jar"],
    );
    let updated_inst = load_instance(&pack).unwrap();
    let rec = load_state(&mc).unwrap().get(&res.profile_key).unwrap().clone();
    assert!(has_pending_update(&updated_inst, &rec));

    let sync_res = sync_profiles_with(
        &mc,
        &[],
        false,
        false,
        false,
        None,
        &loader_fn,
        &icon_fn,
        &|| false,
    )
    .unwrap();
    assert_eq!(sync_res.len(), 1);
    assert_eq!(sync_res[0].version_id, "neoforge-21.1.95");
    assert!(sync_res[0]
        .changes
        .iter()
        .any(|c| c.contains("neoforge-21.1.70 -> neoforge-21.1.95")));
    assert_eq!(
        *installed.borrow(),
        vec!["neoforge-21.1.70", "neoforge-21.1.95"]
    );
}

#[test]
fn test_copy_sync_preserves_user_data_and_removes_stale_mods() {
    let tmp = tempdir().unwrap();
    let cf = tmp.path().join("cf");
    let mc = tmp.path().join(".minecraft");
    let pack = create_cf_pack(
        &cf,
        "CopyPack",
        "1.21.1",
        6,
        "neoforge-21.1.70",
        "21.1.70",
        6144,
        1001,
        &["old-mod-1.0.jar", "shared-1.0.jar"],
    );
    let inst = load_instance(&pack).unwrap();

    let loader_fn = |_: &Path, l: &ModLoaderInfo, _: Option<&Path>, _: bool, _: bool| {
        Ok((format!("neoforge-{}", l.version), false))
    };
    let icon_fn = |_: &CurseForgeInstance, _: Option<&Path>| Ok((None, None));

    let res = import_instance_with(
        &inst,
        &mc,
        &ImportOptions {
            mode: ImportMode::Copy,
            enable_icon: false,
            ..Default::default()
        },
        None,
        &loader_fn,
        &icon_fn,
        &|| false,
    )
    .unwrap();
    let copy_dir = res.game_dir.clone();
    assert!(copy_dir.join("mods/old-mod-1.0.jar").is_file());

    // User creates saves, options, servers, screenshots, journeymap
    fs::create_dir_all(copy_dir.join("saves/MyWorld")).unwrap();
    fs::write(copy_dir.join("saves/MyWorld/level.dat"), "WORLD").unwrap();
    fs::write(copy_dir.join("options.txt"), "fov:90\n").unwrap();
    fs::write(copy_dir.join("servers.dat"), "SERVERS").unwrap();
    fs::create_dir_all(copy_dir.join("screenshots")).unwrap();
    fs::write(copy_dir.join("screenshots/shot.png"), "IMG").unwrap();
    fs::create_dir_all(copy_dir.join("journeymap")).unwrap();
    fs::write(copy_dir.join("journeymap/data.json"), "{}").unwrap();

    // Update CurseForge pack
    fs::remove_file(pack.join("mods/old-mod-1.0.jar")).unwrap();
    fs::write(pack.join("mods/new-mod-2.0.jar"), "new").unwrap();
    fs::write(pack.join("config/pack.toml"), "v = 2\n").unwrap();

    sync_profiles_with(
        &mc,
        &[],
        false,
        false,
        false,
        None,
        &loader_fn,
        &icon_fn,
        &|| false,
    )
    .unwrap();

    assert!(!copy_dir.join("mods/old-mod-1.0.jar").exists());
    assert!(copy_dir.join("mods/new-mod-2.0.jar").is_file());
    assert_eq!(
        fs::read_to_string(copy_dir.join("config/pack.toml")).unwrap(),
        "v = 2\n"
    );
    assert_eq!(
        fs::read_to_string(copy_dir.join("saves/MyWorld/level.dat")).unwrap(),
        "WORLD"
    );
    assert_eq!(
        fs::read_to_string(copy_dir.join("options.txt")).unwrap(),
        "fov:90\n"
    );
    assert_eq!(
        fs::read_to_string(copy_dir.join("servers.dat")).unwrap(),
        "SERVERS"
    );
    assert_eq!(
        fs::read_to_string(copy_dir.join("screenshots/shot.png")).unwrap(),
        "IMG"
    );
    assert_eq!(
        fs::read_to_string(copy_dir.join("journeymap/data.json")).unwrap(),
        "{}"
    );

    // Launcher running check blocks import
    assert!(import_instance_with(
        &inst,
        &mc,
        &ImportOptions::default(),
        None,
        &loader_fn,
        &icon_fn,
        &|| true
    )
    .is_err());

    // Remove --delete-copy deletes copy, never source
    let (_, deleted) = remove_imported_profile_with(&mc, "CopyPack", true, false, &|| false).unwrap();
    assert!(deleted);
    assert!(!copy_dir.exists());
    assert!(pack.is_dir());
    assert!(load_state(&mc).unwrap().is_empty());
}

#[test]
fn test_copy_instance_files_rejects_same_dir_and_skips_curseclient() {
    let tmp = tempdir().unwrap();
    let src = tmp.path().join("src");
    let dst = tmp.path().join("dst");
    fs::create_dir_all(src.join("mods")).unwrap();
    fs::write(src.join(".curseclient"), "internal").unwrap();
    fs::write(src.join("mods/a.jar"), "a").unwrap();

    copy_instance_files(&src, &dst, false).unwrap();
    assert!(!dst.join(".curseclient").exists());
    assert!(dst.join("mods/a.jar").is_file());
    assert!(copy_instance_files(&src, &src, false).is_err());
}

// ---------- cli & interactive ----------

#[test]
fn test_cli_global_flags_after_subcommand() {
    let cli = Cli::try_parse_from([
        "cf-import",
        "import",
        "All the Mods 10",
        "--copy",
        "--dry-run",
        "--ram",
        "6G",
    ])
    .unwrap();
    assert!(cli.dry_run);
    match cli.command {
        Some(Commands::Import {
            packs, copy, ram, ..
        }) => {
            assert_eq!(packs, vec!["All the Mods 10"]);
            assert!(copy);
            assert_eq!(ram.as_deref(), Some("6G"));
        }
        other => panic!("unexpected command: {other:?}"),
    }
}

#[test]
fn test_real_curseforge_is_memory_override_and_url_profile_image() {
    let tmp = tempdir().unwrap();
    let pack = tmp.path().join("FTBEvo2");
    fs::create_dir_all(&pack).unwrap();
    fs::write(
        pack.join("minecraftinstance.json"),
        json!({
            "name": "FTB Evolution 2",
            "gameVersion": "26.1.2",
            "baseModLoader": {
                "name": "neoforge-26.1.2.130",
                "type": 6,
                "forgeVersion": "26.1.2.130",
                "minecraftVersion": "26.1.2"
            },
            "isMemoryOverride": false,
            "allocatedMemory": 4096,
            "profileImagePath": "https://media.forgecdn.net/avatars/thumbnails/2099/435/256/256/639269727679689607.png",
            "installedModpack": null
        })
        .to_string(),
    )
    .unwrap();

    let inst = load_instance(&pack).unwrap();
    assert_eq!(inst.allocated_memory_mb, None);
    assert_eq!(inst.profile_image_path, None);
    assert_eq!(
        inst.thumbnail_url.as_deref(),
        Some("https://media.forgecdn.net/avatars/thumbnails/2099/435/256/256/639269727679689607.png")
    );
}

#[test]
fn test_sync_offline_preserves_existing_icon() {
    let tmp = tempdir().unwrap();
    let cf = tmp.path().join("cf");
    let mc = tmp.path().join(".minecraft");
    let pack = create_cf_pack(
        &cf,
        "IconPack",
        "1.21.1",
        6,
        "neoforge-21.1.70",
        "21.1.70",
        4096,
        100,
        &["a.jar"],
    );
    let inst = load_instance(&pack).unwrap();
    let loader_fn = |_: &Path, l: &ModLoaderInfo, _: Option<&Path>, _: bool, _: bool| {
        Ok((format!("neoforge-{}", l.version), false))
    };

    let res = import_instance_with(
        &inst,
        &mc,
        &ImportOptions {
            mode: ImportMode::Link,
            enable_icon: true,
            ..Default::default()
        },
        None,
        &loader_fn,
        &|_, _| Ok((Some("data:image/png;base64,SAVEDICON".into()), None)),
        &|| false,
    )
    .unwrap();
    assert_eq!(
        read_launcher_profiles(&mc).unwrap()["profiles"][&res.profile_key]["icon"],
        "data:image/png;base64,SAVEDICON"
    );

    // Sync while offline: icon resolver fails with warning, existing icon MUST stay intact.
    let sync_res = sync_profiles_with(
        &mc,
        &[],
        false,
        false,
        false,
        None,
        &loader_fn,
        &|_, _| Ok((None, Some("offline".into()))),
        &|| false,
    )
    .unwrap();
    assert_eq!(sync_res.len(), 1);
    assert!(sync_res[0].warnings.iter().any(|w| w.contains("offline")));
    assert_eq!(
        read_launcher_profiles(&mc).unwrap()["profiles"][&res.profile_key]["icon"],
        "data:image/png;base64,SAVEDICON"
    );
}

#[test]
fn test_interactive_import_and_exit() {
    let tmp = tempdir().unwrap();
    let cf = tmp.path().join("Instances");
    let mc = tmp.path().join(".minecraft");
    fs::create_dir_all(&mc).unwrap();
    create_cf_pack(
        &cf,
        "BetterMC",
        "1.21.1",
        4,
        "fabric-0.16.5-1.21.1",
        "0.16.5",
        4096,
        100,
        &["cool.jar"],
    );

    let mut input = Cursor::new(b"1\n1\nl\n\nn\n5\n".to_vec());
    let mut output = Vec::new();
    let code = run_interactive_with(
        &mut input,
        &mut output,
        &mc,
        cf,
        false,
        false,
        &|inst, mc_dir, opts, cf_dir| {
            import_instance_with(
                inst,
                mc_dir,
                opts,
                cf_dir,
                &|_, l, _, _, _| Ok((format!("fabric-loader-{}-{}", l.version, l.mc_version), false)),
                &|_, _| Ok((None, None)),
                &|| false,
            )
        },
        &|_, _, _, _, _, _| Ok(Vec::new()),
        &|_, _, _, _| unreachable!(),
    )
    .unwrap();

    assert_eq!(code, 0);
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("BetterMC"));
    assert!(text.contains("Goodbye!"));
    assert_eq!(load_state(&mc).unwrap().len(), 1);
}
