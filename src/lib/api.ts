import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Status =
  | { status: "stopped" | "starting" | "running" | "elsewhere" | "stopping" }
  | { status: "failed"; message: string };

export type Server = Status & {
  id: string;
  group: string;
  name: string;
  port: number;
  hasUrl: boolean;
  /** Stopping ends another program's process, so ask first. */
  confirmStop: boolean;
};

export interface View {
  servers: Server[];
  configError: string | null;
}

export interface Owner {
  pid: number;
  name: string;
  command: string;
}

export const onView = (show: (view: View) => void) =>
  listen<View>("server-status", (event) => show(event.payload));

export const listServers = () => invoke<View>("list_servers");
export const startServer = (id: string) => invoke<void>("start_server", { id });
export const stopServer = (id: string) => invoke<void>("stop_server", { id });
export const getPortOwner = (id: string) => invoke<Owner | null>("get_port_owner", { id });
export const stopPortOwner = (id: string, pid: number) =>
  invoke<void>("stop_port_owner", { id, pid });
export const getLogs = (id: string) => invoke<string[]>("get_logs", { id });
export const openServer = (id: string) => invoke<void>("open_server", { id });
export const openConfig = () => invoke<void>("open_config");
export const reloadConfig = () => invoke<View>("reload_config");
