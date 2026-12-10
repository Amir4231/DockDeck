import { createRoot } from "react-dom/client";
import { BrowserRouter } from "react-router-dom";
import App from "./App";
import "./index.css";

// Default to 21st.dev Darkmatter Dark (with crisp Warm Stone Light mode toggle)
const savedTheme = localStorage.getItem("dockdeck_theme");
if (savedTheme === "light") {
  document.documentElement.removeAttribute("data-theme");
} else {
  document.documentElement.setAttribute("data-theme", "dark");
}

createRoot(document.getElementById("root")!).render(
  <BrowserRouter>
    <App />
  </BrowserRouter>
);
