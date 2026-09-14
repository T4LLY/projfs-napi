import { link, rename, unlink, writeFile } from "node:fs/promises";

const [operation, source, destination] = process.argv.slice(2);

switch (operation) {
  case "create":
    if (!source) throw new Error("create requires a file path");
    await writeFile(source, "local file", { flag: "wx" });
    break;
  case "link":
    if (!source || !destination) throw new Error("link requires source and destination paths");
    await link(source, destination);
    break;
  case "rename":
    if (!source || !destination) throw new Error("rename requires source and destination paths");
    await rename(source, destination);
    break;
  case "unlink":
    if (!source) throw new Error("unlink requires a file path");
    await unlink(source);
    break;
  default:
    throw new Error(`unknown notification client operation: ${operation ?? "<missing>"}`);
}
