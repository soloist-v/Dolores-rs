use dolores_infra::{
    database::model::{
        AgentKind, DEFAULT_PROJECT_ID, SessionData, SessionStatus, Table, WorkspaceKind,
    },
    storage::data_home::DataHome,
};
use dolores_server::{Server, ServerOptions, api::session_workspace_path};
use std::sync::Arc;

#[tokio::test]
async fn workspace_lookup_reuses_the_server_owner_and_reports_missing_paths() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let data = DataHome::open(home.path().to_path_buf()).await.unwrap();
    let store = data.create_session().await.unwrap();
    let now = chrono::Utc::now();
    let session = SessionData {
        id: store.session_id().into(),
        name: "workspace lookup".into(),
        agent_kind: AgentKind::Main,
        parent_id: None,
        current_model_id: None,
        project_id: DEFAULT_PROJECT_ID.into(),
        workspace_path: workspace.path().to_string_lossy().into_owned(),
        workspace_kind: WorkspaceKind::External,
        session_dir: store.root().to_string_lossy().into_owned(),
        status: SessionStatus::Ready,
        extra_data: Default::default(),
        conversation_path: store.conversation_db().to_string_lossy().into_owned(),
        latest_usage_json: None,
        created_at: now,
        updated_at: now,
    };
    session.upsert(data.db_pool()).await.unwrap();
    let mut server = Server::start(ServerOptions {
        data_home: Some(home.path().to_owned()),
        ..Default::default()
    })
    .await
    .unwrap();
    let app = server.application();
    let core = app.core().await.unwrap();
    // The real installer host already owns its lock. Folder lookup must be a
    // read on this service, without creating a second host or requiring an Agent.
    for _ in 0..2 {
        assert_eq!(
            session_workspace_path(&core, &session.id).await.unwrap(),
            workspace.path()
        );
        assert!(Arc::ptr_eq(&core, &app.core().await.unwrap()));
        assert!(core.run_snapshot(&session.id).is_none());
    }
    assert!(
        session_workspace_path(&core, " ")
            .await
            .unwrap_err()
            .to_string()
            .contains("Select a session")
    );
    assert!(
        session_workspace_path(&core, "missing-session")
            .await
            .is_err()
    );
    workspace.close().unwrap();
    assert!(
        session_workspace_path(&core, &session.id)
            .await
            .unwrap_err()
            .to_string()
            .contains("Workspace does not exist")
    );
    server.shutdown().await.unwrap();
}
