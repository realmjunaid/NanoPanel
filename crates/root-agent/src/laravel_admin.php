<?php
// NanoPanel: list Laravel users or reset a password, run as the site user
// in the app folder. Input (JSON) comes on stdin, never on the command line.
$in = json_decode((string) stream_get_contents(STDIN), true);
if (!is_array($in) || !isset($in['action'])) { fwrite(STDERR, "bad input\n"); exit(3); }
$root = getcwd();
if (!is_file($root . '/vendor/autoload.php') || !is_file($root . '/bootstrap/app.php')) {
    fwrite(STDERR, "Laravel is not installed here (run composer install first)\n");
    exit(4);
}
require $root . '/vendor/autoload.php';
$app = require $root . '/bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();
$model = config('auth.providers.users.model') ?: 'App\\Models\\User';
$find = function (string $who) use ($model) {
    $u = $model::query()->where('email', $who)->first();
    if (!$u && Illuminate\Support\Facades\Schema::hasColumn((new $model)->getTable(), 'name')) {
        $u = $model::query()->where('name', $who)->first();
    }
    return $u;
};
if ($in['action'] === 'list') {
    foreach ($model::query()->orderBy((new $model)->getKeyName())->limit(100)->get() as $u) {
        echo ($u->email ?? $u->name ?? $u->getKey()), "\n";
    }
    exit(0);
}
if ($in['action'] === 'reset') {
    $u = $find((string) $in['user']);
    if (!$u) { fwrite(STDERR, "No user " . $in['user'] . "\n"); exit(2); }
    $u->password = Illuminate\Support\Facades\Hash::make((string) $in['password']);
    $u->save();
    echo "Password changed for " . $in['user'] . ".\n";
    exit(0);
}
exit(3);
