import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { LocalizationProvider } from "./localization";
import "./styles.css";

const colorScheme = window.matchMedia("(prefers-color-scheme: dark)");
document.documentElement.classList.toggle("dark", colorScheme.matches);
colorScheme.addEventListener("change", (event) => {
  document.documentElement.classList.toggle("dark", event.matches);
});

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <LocalizationProvider>
      <App />
    </LocalizationProvider>
  </React.StrictMode>,
);
