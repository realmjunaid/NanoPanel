# NanoPanel one-click admin sign-in for Flask. Add once.
import hashlib, hmac, os, time
from flask import abort, redirect, request

@app.get("/_nanopanel/login")
def nanopanel_login():
    path = os.path.expanduser("~/.nanopanel/admin-login")
    try:
        raw = open(path).read().strip()
    except OSError:
        raw = ""
    try:
        os.remove(path)  # single use
    except OSError:
        pass
    parts = raw.split("|")
    got = hashlib.sha256(request.args.get("token", "").encode()).hexdigest()
    if len(parts) != 3 or time.time() > int(parts[2]) or not hmac.compare_digest(got, parts[0]):
        abort(403)
    # Sign parts[1] in with YOUR auth here, for example:
    # login_user(User.query.filter_by(email=parts[1]).first())
    return redirect("/admin")
