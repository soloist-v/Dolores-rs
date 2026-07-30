import { Component, type ErrorInfo, type ReactNode } from "react";
import { RefreshCw } from "lucide-react";
import { reportFrontendError } from "./frontendDiagnostics";

type AppErrorBoundaryProps = {
  children: ReactNode;
  windowLabel: string;
};

type AppErrorBoundaryState = {
  error: Error | null;
};

export class AppErrorBoundary extends Component<
  AppErrorBoundaryProps,
  AppErrorBoundaryState
> {
  state: AppErrorBoundaryState = { error: null };

  static getDerivedStateFromError(error: Error): AppErrorBoundaryState {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    reportFrontendError(
      "react-render",
      error,
      this.props.windowLabel,
      info.componentStack ?? undefined,
    );
  }

  render() {
    const { error } = this.state;
    if (!error) {
      return this.props.children;
    }

    return (
      <main
        className="frontend-crash-screen"
        data-dolores-app-ready="true"
        role="alert"
      >
        <section className="frontend-crash-content">
          <h1>Dolores couldn't render this window</h1>
          <p>Reload the window to continue. Your sessions and running agents are unaffected.</p>
          <pre>{error.message || error.name}</pre>
          <button type="button" onClick={() => window.location.reload()}>
            <RefreshCw size={15} aria-hidden="true" />
            Reload window
          </button>
        </section>
      </main>
    );
  }
}
