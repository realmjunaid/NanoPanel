// NanoPanel one-click admin sign-in for Express. Add once, before your routes.
const crypto = require("node:crypto");
const fs = require("node:fs");
const path = require("node:path");
const os = require("node:os");

app.get("/_nanopanel/login", (req, res) => {
  const file = path.join(os.homedir(), ".nanopanel", "admin-login");
  let raw = "";
  try { raw = fs.readFileSync(file, "utf8"); } catch {}
  try { fs.unlinkSync(file); } catch {} // single use
  const [hash, user, expires] = raw.trim().split("|");
  const got = crypto.createHash("sha256").update(String(req.query.token || "")).digest("hex");
  const ok = hash && got.length === hash.length &&
    crypto.timingSafeEqual(Buffer.from(got), Buffer.from(hash)) && Date.now() / 1000 <= Number(expires);
  if (!ok) return res.status(403).send("This sign-in link is not valid any more.");
  // Sign `user` in with YOUR auth here, for example:
  // req.session.userId = (await Users.findByEmail(user)).id;
  res.redirect("/admin");
});
