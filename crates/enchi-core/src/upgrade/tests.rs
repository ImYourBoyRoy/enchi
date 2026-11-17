// ./crates/enchi-core/src/upgrade/tests.rs
use super::*;
use tempfile::TempDir;

#[test]
fn plain_patch_line_accepts_only_release_triples() {
    assert_eq!(plain_patch_line("3.14.1").as_deref(), Some("3.14"));
    assert_eq!(plain_patch_line("2.7.18").as_deref(), Some("2.7"));
    for not_plain in [
        "3.14",
        "3.14.1.2",
        "3.15.0a1",
        "3.13.0t",
        "pypy3.11-7.3.19",
        "system",
        "3..1",
    ] {
        assert_eq!(plain_patch_line(not_plain), None, "{not_plain}");
    }
}

#[test]
fn skip_reason_explains_why_a_runtime_is_left_alone() {
    assert!(skip_reason("3.14.1").is_none());
    assert!(skip_reason("system").is_some());
    assert!(skip_reason("3.14.1/envs/app").is_some());
    assert!(skip_reason("pypy3.11-7.3.19").unwrap().contains("PyPy"));
    assert!(skip_reason("3.13.0t").unwrap().contains("free-threaded"));
    assert!(skip_reason("3.15.0rc1").unwrap().contains("pre-release"));
}

#[test]
fn targets_match_exact_names_and_minor_lines_only() {
    let none: Vec<String> = Vec::new();
    assert!(target_matches(&none, "3.14.1"));
    let line = vec!["3.14".to_string()];
    assert!(target_matches(&line, "3.14.1"));
    assert!(
        !target_matches(&line, "3.140.1"),
        "3.14 must not match 3.140.x"
    );
    assert!(!target_matches(&line, "3.13.7"));
    let exact = vec!["3.14.1".to_string()];
    assert!(target_matches(&exact, "3.14.1"));
    assert!(!target_matches(&exact, "3.14.10"));
}

#[test]
fn replace_pin_rewrites_exact_lines_and_keeps_the_rest() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("version");
    fs::write(&file, "3.14.1\n3.13.7\n# note\n").unwrap();
    assert!(replace_pin_in_file(&file, "3.14.1", "3.14.9"));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "3.14.9\n3.13.7\n# note\n"
    );
    assert!(
        !replace_pin_in_file(&file, "3.14.1", "3.14.9"),
        "second run is a no-op"
    );
    assert!(!replace_pin_in_file(&dir.path().join("missing"), "a", "b"));
}

#[test]
fn text_report_lists_status_venvs_and_dry_run_hint() {
    let report = UpgradeReport {
        dry_run: true,
        items: vec![
            RuntimeUpgrade {
                installed: "3.14.1".into(),
                latest: Some("3.14.9".into()),
                status: UpgradeStatus::Available,
                message: String::new(),
                venvs: vec![],
                carried_packages: None,
                carry_error: None,
                repinned: vec![],
                removed_old: false,
            },
            RuntimeUpgrade {
                installed: "3.13.7".into(),
                latest: Some("3.13.7".into()),
                status: UpgradeStatus::UpToDate,
                message: String::new(),
                venvs: vec![],
                carried_packages: None,
                carry_error: None,
                repinned: vec![],
                removed_old: false,
            },
        ],
    };
    let text = render_text(&report).join("\n");
    assert!(text.contains("3.14.1  -> 3.14.9  available"));
    assert!(text.contains("3.13.7  up to date"));
    assert!(text.contains("1 runtime(s) can be upgraded"));
    assert!(!report.has_failures());
}

#[test]
fn partial_and_failed_items_are_failures() {
    let mut item = RuntimeUpgrade {
        installed: "3.14.1".into(),
        latest: Some("3.14.9".into()),
        status: UpgradeStatus::Partial,
        message: "x".into(),
        venvs: vec![],
        carried_packages: None,
        carry_error: None,
        repinned: vec![],
        removed_old: false,
    };
    let mut report = |status| {
        item.status = status;
        UpgradeReport {
            dry_run: false,
            items: vec![item.clone()],
        }
    };
    assert!(report(UpgradeStatus::Partial).has_failures());
    assert!(report(UpgradeStatus::Failed).has_failures());
    assert!(!report(UpgradeStatus::Upgraded).has_failures());
    assert!(!report(UpgradeStatus::Skipped).has_failures());
}

mod finishing {
    use super::*;
    use crate::test_support::{context, freeze, pip_install, real_runtime, write_wheel};

    fn available(old: &str, new: &str) -> RuntimeUpgrade {
        RuntimeUpgrade {
            installed: old.into(),
            latest: Some(new.into()),
            status: UpgradeStatus::Available,
            message: String::new(),
            venvs: vec![],
            carried_packages: None,
            carry_error: None,
            repinned: vec![],
            removed_old: false,
        }
    }

    #[test]
    fn the_global_pin_moves_only_after_the_packages_arrived() {
        let temp = TempDir::new().unwrap();
        let ctx = context(&temp.path().join("root"));
        let wheels = temp.path().join("wheels");
        write_wheel(&wheels, "demo-pkg", "1.0");
        let (Some(old), Some(new)) = (
            real_runtime(&ctx, "3.14.1", &wheels),
            real_runtime(&ctx, "3.14.9", &wheels),
        ) else {
            return;
        };
        pip_install(&old, "demo-pkg==1.0");
        fs::write(ctx.root.join("version"), "3.14.1\n").unwrap();

        let mut item = available("3.14.1", "3.14.9");
        let mut log = Vec::new();
        finish_upgrade(
            &ctx,
            &UpgradeOptions::default(),
            &mut item,
            "3.14.1",
            "3.14.9",
            &mut |l| log.push(l.to_string()),
        );

        assert_eq!(item.status, UpgradeStatus::Upgraded, "{}", item.message);
        assert_eq!(item.carried_packages, Some(1));
        assert_eq!(freeze(&new), ["demo-pkg==1.0"]);
        assert_eq!(
            fs::read_to_string(ctx.root.join("version")).unwrap(),
            "3.14.9\n"
        );
        assert!(
            log.iter().any(|l| l.contains("carried 1 package")),
            "{log:?}"
        );
    }

    #[test]
    fn packages_that_cannot_be_carried_keep_the_pin_on_the_old_patch() {
        let temp = TempDir::new().unwrap();
        let ctx = context(&temp.path().join("root"));
        let wheels = temp.path().join("wheels");
        write_wheel(&wheels, "gpu-pkg", "1.0+cu126");
        let (Some(old), Some(_new)) = (
            real_runtime(&ctx, "3.14.1", &wheels),
            real_runtime(&ctx, "3.14.9", &wheels),
        ) else {
            return;
        };
        pip_install(&old, "gpu-pkg==1.0+cu126");
        fs::write(ctx.root.join("version"), "3.14.1\n").unwrap();

        let options = UpgradeOptions {
            remove_old: true,
            ..UpgradeOptions::default()
        };
        let mut item = available("3.14.1", "3.14.9");
        finish_upgrade(&ctx, &options, &mut item, "3.14.1", "3.14.9", &mut |_| {});

        assert_eq!(item.status, UpgradeStatus::Partial);
        assert!(
            item.carry_error
                .as_deref()
                .is_some_and(|e| e.contains("+cu126"))
        );
        assert!(
            item.message.contains("pins stay on 3.14.1"),
            "{}",
            item.message
        );
        assert_eq!(
            fs::read_to_string(ctx.root.join("version")).unwrap(),
            "3.14.1\n",
            "the pin must not move to a runtime without its packages"
        );
        assert!(item.repinned.is_empty());
        assert!(
            !item.removed_old,
            "the old runtime holds the packages, so it stays"
        );
        assert!(ctx.versions_dir().join("3.14.1").is_dir());
        assert!(
            render_text(&UpgradeReport {
                dry_run: false,
                items: vec![item]
            })
            .join("\n")
            .contains("packages NOT carried")
        );
    }

    #[test]
    fn no_packages_skips_the_carry_and_moves_the_pin_as_before() {
        let temp = TempDir::new().unwrap();
        let ctx = context(&temp.path().join("root"));
        let wheels = temp.path().join("wheels");
        write_wheel(&wheels, "demo-pkg", "1.0");
        let (Some(old), Some(new)) = (
            real_runtime(&ctx, "3.14.1", &wheels),
            real_runtime(&ctx, "3.14.9", &wheels),
        ) else {
            return;
        };
        pip_install(&old, "demo-pkg==1.0");
        fs::write(ctx.root.join("version"), "3.14.1\n").unwrap();
        let options = UpgradeOptions {
            skip_packages: true,
            ..UpgradeOptions::default()
        };
        let mut item = available("3.14.1", "3.14.9");
        finish_upgrade(&ctx, &options, &mut item, "3.14.1", "3.14.9", &mut |_| {});
        assert_eq!(item.status, UpgradeStatus::Upgraded);
        assert!(freeze(&new).is_empty());
        assert_eq!(
            fs::read_to_string(ctx.root.join("version")).unwrap(),
            "3.14.9\n"
        );
    }
}
