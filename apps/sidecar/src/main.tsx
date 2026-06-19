import React from "react";
import { createRoot } from "react-dom/client";
import { SidecarApp } from "./app/SidecarApp";
import "./styles.css";

createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <SidecarApp />
  </React.StrictMode>,
);
