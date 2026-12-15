//! Non-modal timeout notification for gameplay, including tray-only capture.
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager, ToastTemplateType};
use windows::core::{HSTRING, Result};

pub(crate) fn show(app_id: &str, title: &str, message: &str) -> Result<()> {
    let toast = notification(title, message)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?.Show(&toast)
}

fn notification(title: &str, message: &str) -> Result<ToastNotification> {
    let doc = ToastNotificationManager::GetTemplateContent(ToastTemplateType::ToastText02)?;
    let fields = doc.GetElementsByTagName(&HSTRING::from("text"))?;
    fields.Item(0)?.SetInnerText(&HSTRING::from(title))?;
    fields.Item(1)?.SetInnerText(&HSTRING::from(message))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    // Replace the previous attempt in Notification Center.
    toast.SetTag(&HSTRING::from("encoder-timeout"))?;
    Ok(toast)
}

#[test]
fn timeout_toast_keeps_literal_text_and_replaces_the_previous_attempt() -> Result<()> {
    let toast = notification("Video encoder timed out", "Graphics & Settings → Recording")?;
    let fields = toast.Content()?.GetElementsByTagName(&HSTRING::from("text"))?;
    assert_eq!(fields.Item(0)?.InnerText()?, "Video encoder timed out");
    assert_eq!(fields.Item(1)?.InnerText()?, "Graphics & Settings → Recording");
    assert_eq!(toast.Tag()?, "encoder-timeout");
    Ok(())
}
