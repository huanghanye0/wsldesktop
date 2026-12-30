// Central icon gateway for the app. Only imported icons ship in the bundle.
import {
  Activity,
  ArrowLeft,
  ChevronDown,
  ChevronRight,
  CircleCheck,
  ClipboardPaste,
  Container,
  Copy,
  Cpu,
  Cube,
  Database,
  Download,
  ExternalLink,
  FileText,
  HardDrive,
  Home,
  Info,
  KeyRound,
  Layers,
  LineIcon,
  Loader,
  Maximize,
  Minimize,
  Monitor,
  Moon,
  MoreHorizontal,
  Network,
  Package,
  PanelBottom,
  Play,
  Plus,
  Power,
  Search,
  Settings,
  Sidebar,
  Sun,
  Sync,
  Terminal,
  Trash,
  TriangleAlert,
  Wrench,
  X,
} from "kubai-icons-nsh/line";

/** App icon names mapped to Kubai line icons. */
const icons = {
  activity: Activity,
  arrowLeft: ArrowLeft,
  boxes: Cube,
  chevronDown: ChevronDown,
  chevronRight: ChevronRight,
  circleCheck: CircleCheck,
  clipboardPaste: ClipboardPaste,
  container: Container,
  copy: Copy,
  cpu: Cpu,
  database: Database,
  download: Download,
  ellipsis: MoreHorizontal,
  externalLink: ExternalLink,
  fileText: FileText,
  hardDrive: HardDrive,
  house: Home,
  info: Info,
  keyRound: KeyRound,
  layers: Layers,
  loader: Loader,
  maximize: Maximize,
  minimize: Minimize,
  monitor: Monitor,
  moon: Moon,
  network: Network,
  package: Package,
  panelBottom: PanelBottom,
  panelLeft: Sidebar,
  play: Play,
  plus: Plus,
  power: Power,
  refresh: Sync,
  search: Search,
  settings: Settings,
  squareTerminal: Terminal,
  sun: Sun,
  terminal: Terminal,
  trash: Trash,
  triangleAlert: TriangleAlert,
  wrench: Wrench,
  x: X,
} as const;

/** Name of an icon in the app set. */
export type AppIconName = keyof typeof icons;

/** Props for {@link AppIcon}. */
export interface AppIconProps {
  name: AppIconName;
  size?: number;
  class?: string;
}

/** Draws a Kubai line icon. */
export function AppIcon(props: AppIconProps) {
  return (
    <LineIcon
      icon={icons[props.name]}
      size={props.size ?? 16}
      strokeWidth={2}
      class={props.class}
    />
  );
}
