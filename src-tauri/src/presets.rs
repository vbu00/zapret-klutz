//! Готовые наборы для игр: имена, адреса и игровой фильтр одной кнопкой.
//!
//! Чтобы игра пошла через обход, ему нужно знать три вещи: имена сайта и
//! лаунчера (вход, магазин, обновления идут по HTTPS), адреса игровых
//! серверов (в матче имени в трафике нет) и игровой фильтр — без него
//! конфиг не трогает высокие порты вовсе. По отдельности всё это в Klutz
//! было, но собрать самому — три разных экрана и сбор адресов посреди
//! матча. Для игр с известной сетью это лишнее: сети известны заранее.

use std::path::Path;

use serde::Serialize;

use crate::gamescan::{self, Target};

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    /// Имена для списка «обходить». Поддомены правило накрывает само.
    pub domains: &'static [&'static str],
    pub asn: &'static str,
    /// Сети оператора. Сведены: вместо сорока /24 — накрывающая их /17.
    pub nets: &'static [&'static str],
    /// Цель для тестов и самолечения: по ней видно, жива ли игра.
    pub target_host: &'static str,
}

/// Roblox: свои серверы имён и своя сеть, AS22697.
///
/// Сети — объявленные AS22697 по RIPE (announced-prefixes), сверено
/// 2026-10-04: 128.116.0.0/17 накрывает все её /24 из 128.116, IPv6 —
/// 2620:135:6000::/40 накрывает все /48 из 2620:135:60xx. Картинки и файлы
/// игр идут с поддоменов rbxcdn.com через Akamai и CloudFront — эти сети
/// чужие и общие, в список адресов им нельзя; они проходят по имени.
pub const ROBLOX: Preset = Preset {
    id: "roblox",
    name: "Roblox",
    domains: &["roblox.com", "rbxcdn.com", "rbxinfra.com", "rbx.com", "robloxlabs.com", "robloxdev.com"],
    asn: "22697",
    nets: &[
        "128.116.0.0/17",
        "103.140.28.0/23",
        "141.193.3.0/24",
        "205.201.62.0/24",
        "2620:2b:e000::/48",
        "2620:135:6000::/40",
    ],
    target_host: "apis.roblox.com",
};

pub const ALL: &[&Preset] = &[&ROBLOX];

pub fn find(id: &str) -> Option<&'static Preset> {
    ALL.iter().copied().find(|p| p.id == id)
}

fn nets(p: &Preset) -> Vec<String> {
    p.nets.iter().map(|n| n.to_string()).collect()
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct PresetState {
    pub id: &'static str,
    pub name: &'static str,
    /// Набор включён: имена в «обходить», сети в одном из списков адресов.
    pub applied: bool,
    /// Игровые серверы в «не трогать»: имена через обход, матч — напрямую.
    pub skip: bool,
    pub domains: usize,
    pub nets: usize,
}

pub fn state(root: &Path, p: &Preset) -> PresetState {
    let held = |target| {
        let saved = gamescan::saved_ips_in(root, target);
        p.nets.iter().all(|n| saved.iter().any(|s| s == n))
    };
    let names = p.domains.iter().any(|d| crate::lists::in_user_include(root, d));
    let bypass = held(Target::Bypass);
    let skip = held(Target::Skip);
    PresetState {
        id: p.id,
        name: p.name,
        applied: names && (bypass || skip),
        skip,
        domains: p.domains.len(),
        nets: p.nets.len(),
    }
}

/// Включает набор. Возвращает режим игрового фильтра, который получился.
///
/// Фильтр только расширяем: стоял «TCP» для другой игры — станет «всё», а
/// не «UDP». Выключать чужое мы не вправе.
pub fn apply(root: &Path, p: &Preset) -> Result<&'static str, String> {
    for d in p.domains {
        crate::lists::add(root, d, false)?;
    }
    gamescan::put_group(root, Target::Bypass, p.asn, p.name, &nets(p))?;
    let was = crate::toggles::current_game_filter(root);
    let mode = gamescan::режим_фильтра(&was, true, false);
    if mode != was {
        crate::toggles::set_game_filter(root, mode)?;
    }
    Ok(mode)
}

/// Игровые серверы — в «не трогать» или обратно в обход. Имена остаются.
///
/// Нужно на случай, когда матч провайдер не режет: тогда обход только
/// подмешивает в игровой UDP поддельные пакеты, и игра лагает. Ровно так
/// было с Valorant (см. `gamescan::Target`).
pub fn set_skip(root: &Path, p: &Preset, skip: bool) -> Result<(), String> {
    let target = if skip { Target::Skip } else { Target::Bypass };
    gamescan::put_group(root, target, p.asn, p.name, &nets(p))
}

/// Убирает набор: имена и сети. Игровой фильтр не трогаем — им могут
/// пользоваться и другие игры, а без адресов он и так ни к чему не применится.
pub fn remove(root: &Path, p: &Preset) -> Result<(), String> {
    for d in p.domains {
        crate::lists::forget(root, d)?;
    }
    let n = nets(p);
    gamescan::remove_from(root, Target::Bypass, &n)?;
    gamescan::remove_from(root, Target::Skip, &n)?;
    Ok(())
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use std::fs;

    fn release(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("klutz-preset-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("lists")).unwrap();
        fs::create_dir_all(dir.join("utils")).unwrap();
        crate::maintenance::ensure_user_lists(&dir);
        // Так лежит в свежем релизе: режим «none», одна заглушка.
        fs::write(dir.join("lists").join("ipset-all.txt"), "203.0.113.113/32\n").unwrap();
        dir
    }

    #[test]
    fn сети_набора_корректны() {
        for p in ALL {
            assert!(!p.domains.is_empty() && !p.nets.is_empty(), "{}", p.id);
            for n in p.nets {
                assert!(gamescan::адрес_или_сеть(n), "{}: {n}", p.id);
            }
            for d in p.domains {
                assert_eq!(crate::lists::site_host(d).as_deref(), Ok(*d), "{}: {d}", p.id);
            }
        }
        assert!(find("roblox").is_some() && find("нет-такого").is_none());
    }

    #[test]
    fn включить_перевести_и_убрать() {
        let dir = release("cycle");
        let lists = dir.join("lists");
        assert!(!state(&dir, &ROBLOX).applied);

        assert_eq!(apply(&dir, &ROBLOX).unwrap(), "udp");
        let st = state(&dir, &ROBLOX);
        assert!(st.applied && !st.skip, "{st:?}");
        let ipset = fs::read_to_string(lists.join("ipset-all.txt")).unwrap();
        assert!(ipset.contains("128.116.0.0/17"), "{ipset}");
        // Заглушка «none» ушла: рядом с сетями она значила бы «список пуст».
        assert!(!ipset.lines().any(|l| l.trim() == "203.0.113.113/32"), "{ipset}");
        let inc = fs::read_to_string(lists.join("list-general-user.txt")).unwrap();
        assert!(inc.lines().any(|l| l == "roblox.com"), "{inc}");
        assert_eq!(crate::toggles::current_game_filter(&dir), "udp");

        // Повторное включение ничего не дублирует.
        apply(&dir, &ROBLOX).unwrap();
        let again = fs::read_to_string(lists.join("ipset-all.txt")).unwrap();
        assert_eq!(again.matches("128.116.0.0/17").count(), 1, "{again}");

        // Матч напрямую: сети переезжают в «не трогать», из обхода уходят.
        set_skip(&dir, &ROBLOX, true).unwrap();
        let st = state(&dir, &ROBLOX);
        assert!(st.applied && st.skip, "{st:?}");
        assert!(!gamescan::saved_ips_in(&dir, Target::Bypass).iter().any(|n| n == "128.116.0.0/17"));
        set_skip(&dir, &ROBLOX, false).unwrap();
        assert!(!state(&dir, &ROBLOX).skip);

        remove(&dir, &ROBLOX).unwrap();
        let st = state(&dir, &ROBLOX);
        assert!(!st.applied && !st.skip, "{st:?}");
        let inc = fs::read_to_string(lists.join("list-general-user.txt")).unwrap();
        assert!(!inc.contains("roblox.com"), "{inc}");
        // Сетей не осталось — вернулась заглушка, а не пустой файл: пустой
        // значил бы «обходить все адреса».
        let ipset = fs::read_to_string(lists.join("ipset-all.txt")).unwrap();
        assert!(ipset.contains("203.0.113.113/32"), "{ipset}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn фильтр_только_расширяется() {
        let dir = release("filter");
        crate::toggles::set_game_filter(&dir, "tcp").unwrap();
        assert_eq!(apply(&dir, &ROBLOX).unwrap(), "all");
        let _ = fs::remove_dir_all(&dir);
    }
}
