import globals from "globals";

export default [{
  languageOptions: {
    ecmaVersion: "latest",
    sourceType: "module",
    globals: globals.browser,
  },
  rules: {
    "no-undef": ["error", { typeof: true }],
  },
}];
