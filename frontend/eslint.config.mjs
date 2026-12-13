import { defineConfig, globalIgnores } from "eslint/config";
import nextVitals from "eslint-config-next/core-web-vitals";
import nextTs from "eslint-config-next/typescript";

// The browser's own dialogs block the page and look out of place: questions
// go through components/shared/ConfirmDialog (confirmDialog, choose).
const nativeDialogs = ["confirm", "alert", "prompt"];
const nativeDialogMessage = "Use Rave's own dialog (confirmDialog or choose from components/shared/ConfirmDialog) instead.";

const eslintConfig = defineConfig([
  ...nextVitals,
  ...nextTs,
  {
    files: ["src/**/*.{ts,tsx}"],
    ignores: ["src/**/__tests__/**", "src/**/*.test.{ts,tsx}"],
    rules: {
      "no-restricted-globals": ["error", ...nativeDialogs.map((name) => ({ name, message: nativeDialogMessage }))],
      "no-restricted-properties": [
        "error",
        ...["window", "globalThis", "self"].flatMap((object) =>
          nativeDialogs.map((property) => ({ object, property, message: nativeDialogMessage })),
        ),
      ],
    },
  },
  // Override default ignores of eslint-config-next.
  globalIgnores([
    // Default ignores of eslint-config-next:
    ".next/**",
    "out/**",
    "public/pdfjs/**", // Third-party assets copied by scripts/copy-pdfjs.mjs.
    "build/**",
    "next-env.d.ts",
  ]),
]);

export default eslintConfig;
