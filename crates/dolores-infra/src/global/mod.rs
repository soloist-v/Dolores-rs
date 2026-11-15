use crate::agent::AgentManager;
use crate::storage::DataHome;

#[derive(Clone)]
pub struct GlobalContext {
    agent_manager: AgentManager,
    data_home: DataHome,
    browser: crate::tools::browser::BrowserRegistry,
    runtimes: crate::runtimes::RuntimeLibrary,
}

impl GlobalContext {
    pub fn new(data_home: DataHome) -> Self {
        Self::with_browser(data_home, None)
    }
    pub fn with_browser(
        data_home: DataHome,
        browser: Option<std::sync::Arc<dyn crate::tools::browser::BrowserHost>>,
    ) -> Self {
        Self {
            agent_manager: AgentManager::new(),
            data_home,
            browser: crate::tools::browser::BrowserRegistry::new(browser),
            runtimes: crate::runtimes::RuntimeLibrary::discover(&crate::utils::paths::current_exe_dir().unwrap_or_default()),
        }
    }
}

impl GlobalContext {
    pub fn with_runtime_root(mut self, root: Option<std::path::PathBuf>) -> Self {
        if let Some(root) = root { self.runtimes = crate::runtimes::RuntimeLibrary::at(root); }
        self
    }
    pub fn runtimes(&self) -> crate::runtimes::RuntimeLibrary { self.runtimes.clone() }
    pub fn browser(&self) -> crate::tools::browser::BrowserRegistry {
        self.browser.clone()
    }
    #[inline]
    pub fn agent_manager(&self) -> &AgentManager {
        &self.agent_manager
    }
    #[inline]
    pub fn data_home(&self) -> &DataHome {
        &self.data_home
    }
}
