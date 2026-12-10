# A Windows notification from Corral in WSL: an agent's request waits for your answer
# in herdr. Windows' own notifications, under PowerShell's name, so there is nothing to
# install. Best effort: without them (an old Windows, notifications off), nothing shows.
param(
    [string]$Title = "Corral",
    [string]$Body = ""
)
$ErrorActionPreference = 'Stop'
[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null
[Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null
$t = [System.Security.SecurityElement]::Escape($Title)
$b = [System.Security.SecurityElement]::Escape($Body)
$xml = New-Object Windows.Data.Xml.Dom.XmlDocument
# duration long: about 25 seconds on screen instead of 5, since a request is waiting.
# Silent, with its sound played below: Windows can turn off the sound of one app's
# notifications, and under PowerShell's name nothing says it is Corral's, so the
# notification showed and nobody heard it.
$xml.LoadXml("<toast duration=`"long`"><visual><binding template=`"ToastGeneric`"><text>$t</text><text>$b</text></binding></visual><audio silent=`"true`"/></toast>")
$toast = [Windows.UI.Notifications.ToastNotification]::new($xml)
$app = '{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe'
$notifier = [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier($app)
$notifier.Show($toast)
# Your notification sound (Sound settings, "Notification"), once: none when you chose
# none, or when notifications are off for you or for PowerShell. A sound that can't be
# played doesn't undo the notification, which has shown.
try {
    if ($notifier.Setting -eq [Windows.UI.Notifications.NotificationSetting]::Enabled) {
        $key = 'HKCU:\AppEvents\Schemes\Apps\.Default\Notification.Default\.Current'
        $wav = (Get-ItemProperty -Path $key -ErrorAction SilentlyContinue).'(default)'
        if ($null -eq $wav) { $wav = "$env:WINDIR\Media\Windows Notify System Generic.wav" }
        $wav = [Environment]::ExpandEnvironmentVariables($wav)
        if ($wav -and (Test-Path -LiteralPath $wav)) {
            (New-Object System.Media.SoundPlayer $wav).PlaySync()
        }
    }
} catch { }
