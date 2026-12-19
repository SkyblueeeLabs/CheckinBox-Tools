import React from "react";
import ReactDOM from "react-dom/client";
import MiniPanel from "./components/MiniPanel";
import { initTheme } from "./lib/theme";
import "./styles.css";
import "./mini.css";

initTheme();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <MiniPanel />
  </React.StrictMode>
);
