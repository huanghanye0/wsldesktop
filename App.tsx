// WSLDesktop entry: mounts the root window and application shell.
import { mount } from "nsh";
import { AppRoot } from "./src/app/AppShell";

mount(() => <AppRoot />);
