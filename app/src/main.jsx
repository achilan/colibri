import React from "react";
import { createRoot } from "react-dom/client";
import App from "./App.jsx";
import "./styles.css";

if (navigator.userAgent.includes("Mac")) document.documentElement.classList.add("mac");
createRoot(document.getElementById("root")).render(<App />);
