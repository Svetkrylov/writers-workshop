use super::super::{article_episode_starts, article_scene_frames::collect};
use super::*;

fn get(body: &str) -> Vec<Scene> {
    let names = vec!["Лира".to_string()];
    let selected = writer_archive_core::analysis::encyclopedia::article_passages(body, &names, &[]);
    collect(
        "story",
        body,
        &names,
        &article_episode_starts(body),
        &selected,
    )
}

#[test]
fn reading_mode_links_across_page_break() {
    let body = "[стр. 4, кадр 1] [Том 2, файл a.png, раздел Башня, лист тома 6] Лира, останься!\n\nГлава 5\n[стр. 5, кадр 1] [Том 2, файл b.png, раздел Башня, лист тома 7] Я всего лишь отражение твоей мечты.";
    let scenes = get(body);
    assert_eq!(scenes.len(), 1);
    let ns: Vec<u32> = scenes[0].frames.iter().map(|f| f.n).collect();
    assert_eq!(ns, vec![1, 3]);

    let broken = get(&body.replace("Том 2, файл a.png", "Том 3, файл a.png"));
    assert!(broken.iter().all(|s| s.frames.len() == 1));

    let section = get(&body.replace("раздел Башня, лист тома 7", "раздел Лес, лист тома 7"));
    assert!(section.iter().all(|s| s.frames.iter().all(|f| f.n == 1)));

    let prose = get(&body.replace("Глава 5", "Глава 5\nОбычная проза без разметки."));
    assert!(prose.iter().all(|s| s.frames.iter().all(|f| f.n == 1)));
}

#[test]
fn merges_overlapping_windows_on_one_page() {
    let fill = "спокойный взгляд отражает утренний свет над тихим городом";
    let head = "[Том 2, файл a.png, раздел Башня, лист тома 6]";
    let body = format!(
        "[стр. 5, кадр 1] {head} {fill}.\n\n[стр. 5, кадр 2] {head} Лира, останься со мною здесь!\n\n[стр. 5, кадр 3] {head} {fill}.\n\n[стр. 5, кадр 4] {head} И снова Лира отвечает тихо.\n\n[стр. 5, кадр 5] {head} {fill}.\n\n[стр. 5, кадр 6] {head} {fill}.\n\n[стр. 5, кадр 7] {head} {fill}."
    );
    let scenes = get(&body);
    assert_eq!(scenes.len(), 1);
    let ns: Vec<u32> = scenes[0].frames.iter().map(|f| f.n).collect();
    assert_eq!(ns, vec![1, 2, 3, 4, 5, 6, 7]);
    let anchors: Vec<u32> = scenes[0]
        .frames
        .iter()
        .filter(|f| f.anchor)
        .map(|f| f.n)
        .collect();
    assert_eq!(anchors, vec![2, 4]);
}

#[test]
fn extend_two_scenes_of_five() {
    let names = vec!["Лира".to_string()];
    let mut scenes = Vec::new();
    for s in 1..=5u32 {
        let n0 = (s - 1) * 2 + 1;
        scenes.push(Scene {
            source: "story".into(),
            episode: "1".into(),
            frames: vec![
                Frame {
                    n: n0,
                    page: s,
                    text: format!("кадр {}", n0),
                    anchor: true,
                },
                Frame {
                    n: n0 + 1,
                    page: s,
                    text: "текст".into(),
                    anchor: false,
                },
            ],
        });
    }
    scenes[4].frames[0].text = "Лира, что ты видишь?".into();
    scenes[4].frames[1].text = "Вижу отражение в воде. У меня серебряные волосы.".into();
    let mut proposal = ArticleProposal {
        record_id: "r".into(),
        title: "Лира".into(),
        sections: vec![],
    };
    let mut citations: Vec<WikiCitation> = vec![];
    let mut cb = |_: &str, d: Value| -> crate::settings::Result<Value> {
        if d.get("scenes").is_some() {
            let ids: Vec<u64> = d["scenes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["id"].as_u64().unwrap())
                .collect();
            if ids.contains(&5) {
                return Ok(json!({"facts": [
                    {"scene": 5, "anchor": 9, "refs": [10], "text": "У Лиры серебряные волосы."},
                    {"scene": 5, "anchor": 9, "refs": [10], "text": "Лира видит отражение в воде."},
                    {"scene": 5, "anchor": 9, "refs": [99], "text": "Лира видит отражение."},
                    {"scene": 1, "anchor": 9, "refs": [10], "text": "Лира видит отражение."},
                    {"scene": 5, "anchor": 9, "refs": [10], "text": "Лира видит 7 отражений."},
                    {"scene": 5, "anchor": 8, "refs": [11], "text": "Лира видит отражение."}
                ]}));
            }
            return Ok(json!({"facts": []}));
        }
        assert_eq!(d["items"].as_array().unwrap().len(), 2);
        Ok(json!({"decisions": [
            {"i": 1, "speaker": "Лира о себе", "source": "Лира", "claim": "говорит", "verdict": "OK"},
            {"i": 2, "speaker": "Лира о себе", "source": "Лира", "claim": "говорит", "verdict": "OK"}
        ]}))
    };
    let mut req = ArticleRequests::Serial(&mut cb);
    extend(&scenes, &names, &mut proposal, &mut citations, &mut req).unwrap();
    assert_eq!(proposal.sections.len(), 1);
    assert_eq!(proposal.sections[0].statements.len(), 2);
    let quotes: Vec<&str> = proposal.sections[0]
        .statements
        .iter()
        .flat_map(|s| s.cited_fact_ids.iter().map(String::as_str))
        .collect();
    assert_eq!(quotes.len(), 4);
    let unique: HashSet<&str> = quotes.iter().copied().collect();
    assert_eq!(unique.len(), 2);
    assert_eq!(citations.len(), 2);
    assert!(citations.iter().all(|c| unique.contains(c.0.as_str())));
}

#[test]
fn verify_drops_duplicate_key() {
    let groups = vec![
        Candidate {
            scene: 5,
            anchor: 1,
            refs: vec![2],
            text: "a".into(),
        },
        Candidate {
            scene: 5,
            anchor: 1,
            refs: vec![2],
            text: "b".into(),
        },
    ];
    let v = json!({"decisions": [
        {"i": 1, "speaker": "Лира Лира", "source": "Лира", "claim": "говорит", "verdict": "OK"},
        {"i": 1, "speaker": "Лира Лира", "source": "Лира", "claim": "говорит", "verdict": "OK"},
        {"i": 2, "speaker": "Лира Лира", "source": "Лира", "claim": "говорит", "verdict": "OK"}
    ]});
    let out = verify(&v, &groups).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].text, "b");
}

#[test]
fn verify_drops_ok_without_claim_or_with_dots_source() {
    let groups = vec![
        Candidate {
            scene: 5,
            anchor: 1,
            refs: vec![2],
            text: "a достаточно длинный".into(),
        },
        Candidate {
            scene: 5,
            anchor: 1,
            refs: vec![2],
            text: "b достаточно длинный".into(),
        },
    ];
    let v = json!({"decisions": [
        {"i": 1, "speaker": "Лира Лира", "source": "Лира", "verdict": "OK"},
        {"i": 2, "speaker": "Лира Лира", "source": "...", "claim": "говорит", "verdict": "OK"}
    ]});
    let out = verify(&v, &groups).unwrap();
    assert!(out.is_empty());
}
