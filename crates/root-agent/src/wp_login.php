<?php
/*
 * Plugin Name: NanoPanel sign-in
 * Description: One-time sign-in links from the NanoPanel control panel. Managed by NanoPanel; changes are overwritten.
 */
if (!defined('ABSPATH')) { exit; }
add_action('init', function () {
    if (!isset($_GET['nanopanel_login']) || !is_string($_GET['nanopanel_login'])) { return; }
    nocache_headers();
    $raw = get_option('nanopanel_login');
    // single use: any attempt ends the link
    delete_option('nanopanel_login');
    $parts = is_string($raw) ? explode('|', $raw) : array();
    $token = (string) wp_unslash($_GET['nanopanel_login']);
    if (count($parts) !== 3 || time() > (int) $parts[2] || !hash_equals($parts[0], hash('sha256', $token))) {
        wp_die('This sign-in link is not valid any more. Open WP Admin from NanoPanel again.', 'Sign-in link expired', array('response' => 403));
    }
    $user = get_user_by('login', $parts[1]);
    if (!$user || !user_can($user, 'manage_options')) {
        wp_die('This user cannot sign in to the dashboard.', 'Sign-in failed', array('response' => 403));
    }
    wp_set_current_user($user->ID);
    wp_set_auth_cookie($user->ID, false, is_ssl());
    do_action('wp_login', $user->user_login, $user);
    wp_safe_redirect(admin_url());
    exit;
}, 1);
