import { useEffect, useState } from "react";
import { STORED_AS, choiceFrom, themeFor, type Choice } from "../lib/theme";

// Storage can be switched off or full. The theme then lasts as long as the page.
function stored(): string | null {
  try {
    return localStorage.getItem(STORED_AS);
  } catch {
    return null;
  }
}

function store(choice: Choice) {
  try {
    if (choice === "system") localStorage.removeItem(STORED_AS);
    else localStorage.setItem(STORED_AS, choice);
  } catch {
    /* see above */
  }
}

export function useTheme(): [Choice, (choice: Choice) => void] {
  const [choice, setChoice] = useState<Choice>(() => choiceFrom(stored()));

  useEffect(() => {
    const system = matchMedia("(prefers-color-scheme: dark)");
    const apply = () => {
      document.documentElement.dataset.theme = themeFor(choice, system.matches);
    };
    apply();
    system.addEventListener("change", apply);
    return () => system.removeEventListener("change", apply);
  }, [choice]);

  return [
    choice,
    (next) => {
      store(next);
      setChoice(next);
    },
  ];
}
