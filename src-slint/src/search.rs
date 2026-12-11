use slint::{Model, ModelRc, SharedString};

pub fn indices(model: &ModelRc<SharedString>, query: &str) -> Vec<i32> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..model.row_count() as i32).collect();
    }
    model
        .iter()
        .enumerate()
        .filter(|(_, value)| value.to_lowercase().contains(&query))
        .map(|(index, _)| index as i32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view;

    #[test]
    fn filters_without_changing_original_indices_or_case() {
        let model = view::strings([
            "Арка 1 · Розанна".into(),
            "Арка 2 · Бредт".into(),
            "Розанна и Бредт".into(),
        ]);
        assert_eq!(indices(&model, "  РОЗАННА  "), vec![0, 2]);
        assert_eq!(indices(&model, "арка 2"), vec![1]);
        assert_eq!(indices(&model, "отсутствует"), Vec::<i32>::new());
        assert_eq!(indices(&model, ""), vec![0, 1, 2]);
    }

    #[test]
    fn scans_a_large_model_and_returns_only_matches() {
        let model = view::strings((0..20_000).map(|index| format!("Запись {index}")));
        let matches = indices(&model, "запись 1999");
        assert_eq!(
            matches,
            vec![
                1999, 19_990, 19_991, 19_992, 19_993, 19_994, 19_995, 19_996, 19_997, 19_998,
                19_999
            ]
        );
    }
}
