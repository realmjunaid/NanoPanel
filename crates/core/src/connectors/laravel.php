<?php
// routes/web.php : NanoPanel one-click admin sign-in. Add once.
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Auth;
use Illuminate\Support\Facades\Route;

Route::get('/_nanopanel/login', function (Request $request) {
    $file = getenv('HOME') . '/.nanopanel/admin-login';
    $raw = @file_get_contents($file);
    @unlink($file); // single use: any attempt ends the link
    $parts = $raw === false ? [] : explode('|', trim($raw));
    $token = (string) $request->query('token', '');
    abort_unless(count($parts) === 3 && time() <= (int) $parts[2]
        && hash_equals($parts[0], hash('sha256', $token)), 403, 'This sign-in link is not valid any more.');
    $model = config('auth.providers.users.model');
    $user = $model::where('email', $parts[1])->orWhere('name', $parts[1])->first();
    abort_unless($user, 403);
    Auth::login($user);
    $request->session()->regenerate();
    return redirect('/admin'); // your admin page
})->middleware('web');
