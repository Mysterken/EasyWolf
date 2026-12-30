package com.easywolf.player;

import android.app.AlertDialog;
import android.content.DialogInterface;

/**
 * Asks, with the system's own dialog, whether to leave the running game for another. Run on the
 * UI thread: it shows the dialog, or takes it down once it is dropped.
 */
final class SwitchQuestion
        implements Runnable, DialogInterface.OnClickListener, DialogInterface.OnCancelListener {
    private final EasyWolfActivity activity;
    private final String message;
    private final String leave;
    private final String stay;
    private volatile boolean dropped;
    private AlertDialog dialog;

    SwitchQuestion(EasyWolfActivity activity, String message, String leave, String stay) {
        this.activity = activity;
        this.message = message;
        this.leave = leave;
        this.stay = stay;
    }

    /** Takes the question down; no answer comes of it. */
    void drop() {
        dropped = true;
        activity.runOnUiThread(this);
    }

    @Override
    public void run() {
        if (dropped) {
            if (dialog != null) {
                dialog.dismiss();
                dialog = null;
            }
            return;
        }
        if (activity.isFinishing()) {
            activity.answerSwitch(this, false);
            return;
        }
        dialog = new AlertDialog.Builder(activity, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                .setMessage(message)
                .setPositiveButton(leave, this)
                .setNegativeButton(stay, this)
                .setOnCancelListener(this)
                .show();
    }

    @Override
    public void onClick(DialogInterface shown, int which) {
        if (!dropped) {
            activity.answerSwitch(this, which == DialogInterface.BUTTON_POSITIVE);
        }
    }

    @Override
    public void onCancel(DialogInterface shown) {
        if (!dropped) {
            activity.answerSwitch(this, false);
        }
    }
}
