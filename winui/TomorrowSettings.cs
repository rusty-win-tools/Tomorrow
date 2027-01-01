using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Windows.Storage;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private readonly TextBlock signInState = Paragraph("Checking sign-in settings…");
    private readonly TextBlock profilePath = Paragraph("");
    private readonly Button signInButton = new() { Visibility = Visibility.Collapsed };
    private readonly Button retrySaves = new() { Content = "Retry pending saves", Visibility = Visibility.Collapsed };
    private JsonElement signIn;
    private bool settingSignIn;

    private void ShowSignIn(JsonElement value)
    {
        signIn = value;
        bool managed = Test(value, "managed");
        signInButton.Visibility = ShowIf(!managed);
        if (managed)
        {
            signInState.Text = "Windows manages startup for packaged apps. Use Windows Startup settings to make changes.";
            return;
        }
        bool on = Test(value, "registered");
        signInState.Text = $"{(on ? "Registered" : "Off")}\n{Read(value, "launcher")}";
        signInButton.Content = on ? "Turn off…" : "Enable…";
    }

    private async Task CheckSettingsAsync()
    {
        if (settingSignIn || hostClosing) return;
        settingSignIn = true;
        signInButton.IsEnabled = false;
        try
        {
            var profile = await CallAsync(new { op = "profile" });
            profilePath.Text = Read(profile, "path");
            ShowSignIn(await CallAsync(new { op = "sign_in_status" }));
        }
        catch (Exception ex)
        {
            signInButton.Visibility = Visibility.Collapsed;
            signInState.Text = $"Sign-in unavailable: {ex.Message}";
        }
        finally { settingSignIn = false; signInButton.IsEnabled = true; }
        await RefreshAsync();
    }

    private async Task ChangeSignInAsync()
    {
        if (settingSignIn || !Has(signIn) || Test(signIn, "managed")) return;
        bool current = Test(signIn, "registered");
        string detail = current
            ? "Remove this copy’s sign-in entry for your Windows account. Reminders and the classic app stay unchanged."
            : "Add Tomorrow to the Run key for your Windows account. Windows can open it at sign-in and begin watching your saved reminders. Keep this copy in its current location.";
        if (!await ConfirmAsync(current ? "Stop starting at sign-in?" : "Start Tomorrow at sign-in?",
            $"{detail}\n\n{Read(signIn, "name")}\n{Read(signIn, "launcher")}", current ? "Turn off" : "Enable")) return;
        settingSignIn = true;
        signInButton.IsEnabled = false;
        try
        {
            ShowSignIn(await CallAsync(new { op = "set_sign_in", previous = current, enabled = !current, confirmed = true }));
            Notify(current ? "Sign-in entry removed." : "Sign-in entry registered.", InfoBarSeverity.Success);
        }
        catch
        {
            signInButton.Visibility = Visibility.Collapsed;
            signInState.Text = "Sign-in change not confirmed. Select Recheck to see the current setting.";
            throw;
        }
        finally { settingSignIn = false; signInButton.IsEnabled = true; }
    }

    private async Task ReloadSavedAsync()
    {
        if (submitting || settingSignIn || hostClosing || hostDialog) return;
        if (!await ConfirmAsync("Reload reminders from disk?",
            "Use saved reminders and reviews in Tomorrow’s data folder. Unsaved alert changes and the current draft will be discarded only if both files load successfully. Monitoring will restart with a fresh baseline.",
            "Reload")) return;
        submitting = true;
        composer.IsEnabled = false;
        try
        {
            await SendAsync(new { op = "reload", confirmed = true });
            ResetDraft(default);
            if (snapshot.GetProperty("rules").EnumerateArray().Any(rule => Read(rule, "state") == "alert"))
                await ReviewAlerts();
            else GoTo(0);
            Notify("Saved reminders reloaded.", InfoBarSeverity.Success);
        }
        finally { composer.IsEnabled = true; submitting = false; }
    }

    private static Expander Reference(string title, params (string Label, string Description)[] entries)
    {
        var rows = Stack();
        foreach (var (label, description) in entries)
            rows.Children.Add(RustyUi.Pair(Hint(label), Paragraph(description), 394, .35));
        return new Expander
        {
            Header = title, Content = rows,
            HorizontalAlignment = HorizontalAlignment.Stretch, HorizontalContentAlignment = HorizontalAlignment.Stretch
        };
    }

    private Grid SettingsPage()
    {
        profilePath.IsTextSelectionEnabled = signInState.IsTextSelectionEnabled = true;
        signInButton.Click += async (_, _) => await GuardAsync(ChangeSignInAsync);
        var startup = ActionButton("Windows Startup settings", async () =>
        {
            if (!await Launcher.LaunchUriAsync(new Uri("ms-settings:startupapps")))
                throw new InvalidOperationException("Open Windows Settings → Apps → Startup.");
        });
        var openProfile = ActionButton("Open data folder", async () =>
        {
            var profile = await CallAsync(new { op = "profile" });
            var folder = await StorageFolder.GetFolderFromPathAsync(Read(profile, "path"));
            if (!await Launcher.LaunchFolderAsync(folder))
                throw new InvalidOperationException("Windows could not open Tomorrow’s data folder.");
        });
        retrySaves.Click += async (_, _) => await GuardAsync(async () =>
        {
            if (submitting || !Has(snapshot) || Read(snapshot, "warning").Length == 0) return;
            retrySaves.IsEnabled = false;
            try
            {
                await SendAsync(new { op = "retry" });
                if (Read(snapshot, "warning").Length == 0) Notify("Reminder state saved.", InfoBarSeverity.Success);
            }
            finally { retrySaves.IsEnabled = true; }
        });
        var startupCard = Card(Stack(Heading("Start at sign-in"), signInState,
            RustyUi.Toolbar(signInButton, startup),
            Hint("Startup is off by default. Windows can still block it for your account. Select Recheck after changing Windows settings.")));
        var recovery = Card(Stack(Heading("Local data and recovery"), profilePath,
            RustyUi.Toolbar(retrySaves, openProfile, ActionButton("Reload saved reminders…", ReloadSavedAsync)),
            Hint("Rules, targets and alert history are local, readable JSON. Retry a failed save first. Reload to use an external edit. Restore damaged reminders.json or reviews.json from a known-good copy while Tomorrow is closed.")));
        var body = Stack(RustyUi.Pair(startupCard, recovery, 728),
            Reference("How monitoring works",
                ("While running", "Minimize to keep watching. Closing stops all checks. Each needed source is checked independently about every two seconds. The first successful check sets a baseline."),
                ("Alerts", "An alert restores the window, flashes the taskbar and requests the Windows notification sound. Saved alerts reopen in Alerts."),
                ("Snoozes", "Snoozed reminders resume without a new arrival. Backup and project reminders also require the target to be present.")),
            Reference("Matching and privacy",
                ("Devices", "Match the Plug and Play instance ID, not the display name."),
                ("Folders", "Match the exact folder in File Explorer, not a child folder."),
                ("Networks", "A selected network uses its profile ID. A typed name alone is not proof of trust. No network probes are sent."),
                ("Backups", "Match the volume ID. You check the backup; Tomorrow records only your confirmation."),
                ("Markdown tasks", "With folder-specific permission, read up to 128 UTF-8 notes and retain up to 100 tasks in memory. Links, hidden entries and local ignore rules are respected.")),
            Reference("Keyboard and mouse",
                ("Ctrl+N", "New reminder"), ("Ctrl+Enter", "Save the draft"), ("Ctrl+F", "Search"),
                ("F5", "Refresh"), ("Ctrl+1–5", "Switch pages"), ("Double-click or Enter", "Edit a reminder or use a live context"),
                ("Right-click", "Show actions"), ("Delete", "Review deletion of the selected reminder")));
        return WithStatus(new ScrollViewer { Content = body });
    }
}
