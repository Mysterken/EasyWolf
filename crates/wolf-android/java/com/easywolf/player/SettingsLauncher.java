// crates/wolf-android/java/com/easywolf/player/SettingsLauncher.java
package com.easywolf.player;

/**
 * Opens the system's All files access page on the UI thread. A class of its own, not an anonymous
 * {@link Runnable}: the SDK's d8 crashes on inner classes compiled by a recent JDK.
 */
class SettingsLauncher implements Runnable {
    private final EasyWolfActivity activity;

    SettingsLauncher(EasyWolfActivity activity) {
        this.activity = activity;
    }

    @Override
    public void run() {
        activity.launchAllFilesSettings();
    }
}
