// Brand mark: mythic auspicious-cloud terminal emblem from assets/icon.svg.
import { Image } from "nsh";
import iconAsset from "../../assets/icon.svg";

/** Props for {@link AppLogo}. */
export interface AppLogoProps {
  /** Rendered square size in points. */
  size?: number;
  /** Optional accessible label; omitted makes the mark decorative. */
  label?: string;
}

/** Renders the WSLDesktop brand mark from the bundled SVG asset. */
export function AppLogo(props: AppLogoProps) {
  const s = props.size ?? 24;
  return (
    <Image
      src={iconAsset}
      style={{ width: s, height: s }}
      accessibilityLabel={props.label}
    />
  );
}
