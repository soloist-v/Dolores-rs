import type { SidecarActions } from "../../state/actionContracts";
import { errorMessage } from "../../lib/format";
import { api } from "../../api/operations";
import type { SidecarController } from "../../state/controller";
import { open } from "../../platform/dialogs";
import type {
  SaveDesktopSettingsRequest,
  SaveConfigSettingsRequest,
  SaveCoreConfigRequest,
  SaveProviderRequest,
  SaveModelRequest,
  SaveMcpServerRequest,
  McpServerSettings,
} from "../../api/contracts/settings";
export function createSettingsActions(
  app: SidecarController,
): Pick<
  SidecarActions,
  | "openSettings"
  | "refreshSettingsOverview"
  | "saveDesktopSettings"
  | "saveConfigSettings"
  | "saveCoreConfig"
  | "saveProvider"
  | "deleteProvider"
  | "saveModel"
  | "deleteModel"
  | "setDefaultModel"
  | "saveMcpServer"
  | "installMcpServer"
  | "deleteMcpServer"
  | "saveRule"
  | "deleteRule"
  | "setMcpServerEnabled"
> {
  async function openSettings() {
    const previous =
      app.view.name === "settings" ? app.view.previous : app.view;
    app.setView({ name: "settings", previous });
    await app.refreshSettingsOverview(true);
  }

  async function refreshSettingsOverview(showLoading: boolean) {
    if (showLoading) {
      app.setLoadingSettings(true);
    }
    app.setError(null);
    try {
      const overview = await api.loadSettingsOverview();
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      if (showLoading) {
        app.setLoadingSettings(false);
      }
    }
  }

  async function saveDesktopSettings(request: SaveDesktopSettingsRequest) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      await api.saveDesktopSettings({
        request,
      });
      const overview = await api.loadSettingsOverview();
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function saveConfigSettings(request: SaveConfigSettingsRequest) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.saveConfigSettings({
        request,
      });
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function saveCoreConfig(request: SaveCoreConfigRequest) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.saveCoreConfig({
        request,
      });
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function saveProvider(request: SaveProviderRequest): Promise<boolean> {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.saveProvider({
        request,
      });
      app.setSettings(overview);
      return true;
    } catch (caught) {
      app.setError(errorMessage(caught));
      return false;
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function deleteProvider(id: string): Promise<boolean> {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.deleteProvider({
        request: { id },
      });
      app.setSettings(overview);
      return true;
    } catch (caught) {
      app.setError(errorMessage(caught));
      return false;
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function saveModel(request: SaveModelRequest): Promise<boolean> {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.saveModel({
        request,
      });
      app.setSettings(overview);
      return true;
    } catch (caught) {
      app.setError(errorMessage(caught));
      return false;
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function deleteModel(id: string): Promise<boolean> {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.deleteModel({
        request: { id },
      });
      app.setSettings(overview);
      return true;
    } catch (caught) {
      app.setError(errorMessage(caught));
      return false;
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function setDefaultModel(id: string) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.setDefaultModel({
        request: { id },
      });
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function saveMcpServer(request: SaveMcpServerRequest) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.saveMcpServer({
        request,
      });
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function installMcpServer(): Promise<boolean> {
    app.setError(null);
    try {
      const selected = await open({
        directory: false,
        multiple: false,
        filters: [{ name: "MCP server package", extensions: ["zip"] }],
      });
      if (typeof selected !== "string") {
        return false;
      }
      app.setSavingSettings(true);
      app.setSettings(
        await api.installMcpServer({
          request: { pkgPath: selected },
        }),
      );
      return true;
    } catch (caught) {
      app.setError(errorMessage(caught));
      return false;
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function deleteMcpServer(server: McpServerSettings) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.deleteMcpServer({
        request: { id: server.id },
      });
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function saveRule(request: { id: number; rule: string }) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      await api.saveRule({ request });
      await app.refreshSettingsOverview(false);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function deleteRule(id: number) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      await api.deleteRule({ request: { id } });
      await app.refreshSettingsOverview(false);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }

  async function setMcpServerEnabled(
    server: McpServerSettings,
    enabled: boolean,
  ) {
    app.setSavingSettings(true);
    app.setError(null);
    try {
      const overview = await api.setMcpServerEnabled({
        request: { id: server.id, enabled },
      });
      app.setSettings(overview);
    } catch (caught) {
      app.setError(errorMessage(caught));
    } finally {
      app.setSavingSettings(false);
    }
  }
  return {
    openSettings,
    refreshSettingsOverview,
    saveDesktopSettings,
    saveConfigSettings,
    saveCoreConfig,
    saveProvider,
    deleteProvider,
    saveModel,
    deleteModel,
    setDefaultModel,
    saveMcpServer,
    installMcpServer,
    deleteMcpServer,
    saveRule,
    deleteRule,
    setMcpServerEnabled,
  };
}
