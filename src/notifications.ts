export type NotificationKind =
  | "fileOpened"
  | "newFileCreated"
  | "fileOverwritten"
  | "preDelete"
  | "preRename"
  | "preSetHardlink"
  | "fileRenamed"
  | "hardlinkCreated"
  | "fileHandleClosedNoModification"
  | "fileHandleClosedFileModified"
  | "fileHandleClosedFileDeleted"
  | "filePreConvertToFull";

export interface Notification {
  readonly kind: NotificationKind;
  readonly path: string;
  /** Empty when a rename/hardlink destination lies outside the virtualization root. */
  readonly destinationPath?: string;
  readonly isDirectory: boolean;
  readonly deletedWasModified?: boolean;
  readonly triggeringProcessId: number;
  readonly triggeringProcessImageFileName?: string;
}

export type NotificationSelection = "suppress" | readonly NotificationKind[];

export interface NotificationMapping {
  /** Path relative to the virtualization root. Empty means the root itself. */
  readonly root: string;
  readonly notifications: NotificationSelection;
}
