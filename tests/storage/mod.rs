use replicant_engine::probe::graph_probe;

#[test]
fn grafeo_vectors_are_isolated_and_survive_reopen_and_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("probe");
    let report = graph_probe(&path).unwrap();
    assert_eq!(report.stores, 2);
    assert_eq!(report.foreign_candidates, 0);
    assert_eq!(report.exact_top1_agreements, 4);
    assert!(report.deletion_survived_reopen);
    assert!(
        graph_probe(&path).is_err(),
        "must not overwrite existing data"
    );
}
