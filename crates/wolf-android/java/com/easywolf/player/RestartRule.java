package com.easywolf.player;

/** Whether a destroyed activity is started again. Plain Java, so that it runs off the device. */
final class RestartRule {
    /** A second restart of our own this soon after one is a loop: the app stays closed. */
    static final long GAP_MS = 3000L;

    private RestartRule() {
    }

    /**
     * True when the activity is destroyed to be relaunched (not finished) while the player is
     * looking at it, and we have not restarted within {@link #GAP_MS}. {@code now} and
     * {@code last} count from the boot; {@code last} is 0 before the first restart, and later
     * than {@code now} after a reboot.
     */
    static boolean restarts(boolean relaunch, boolean finishing, boolean shown, long now,
            long last) {
        boolean recent = last > 0 && now >= last && now - last < GAP_MS;
        return relaunch && !finishing && shown && !recent;
    }
}
