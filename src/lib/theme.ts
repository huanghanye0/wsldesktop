// Base app theme tokens read from theme.json for runtime `setTheme` overrides.
import themeJson from "../../theme.json";

export interface BaseThemeCssVars {
  theme: Record<string, string | number>;
  light: Record<string, string | number>;
  dark: Record<string, string | number>;
}

/** The shipped theme.json `cssVars`, used when customizing tokens at runtime. */
export const BASE_THEME_CSS_VARS: BaseThemeCssVars = themeJson.cssVars;
