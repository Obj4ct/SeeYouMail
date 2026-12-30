use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;

use windows::core::{HSTRING, IInspectable, Interface};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{
    ToastActivatedEventArgs, ToastNotification, ToastNotificationManager,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ,
};

use crate::{MailNotification, NotifyAction, PlatformError, Result};

const APP_USER_MODEL_ID: &str = "SeeYouMail.Desktop";

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn register_aumid_registry(icon_path: Option<&PathBuf>) {
    let subkey = to_wide_null(r"Software\Classes\AppUserModelId\SeeYouMail.Desktop");
    let mut hkey: HKEY = ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            ptr::null(),
            0,
            KEY_WRITE,
            ptr::null(),
            &mut hkey,
            ptr::null_mut(),
        )
    };
    if status != 0 || hkey.is_null() {
        return;
    }

    let set_sz = |name: &str, val: &str| {
        let wname = to_wide_null(name);
        let wval = to_wide_null(val);
        unsafe {
            let _ = RegSetValueExW(
                hkey,
                wname.as_ptr(),
                0,
                REG_SZ,
                wval.as_ptr() as *const u8,
                (wval.len() * 2) as u32,
            );
        }
    };

    set_sz("DisplayName", "SeeYouMail 思邮");
    if let Some(icon) = icon_path {
        if icon.exists() {
            set_sz("IconUri", &icon.to_string_lossy());
        }
    }
    unsafe { RegCloseKey(hkey) };
}

pub struct WinToastNotifier {
    on_action: Arc<dyn Fn(NotifyAction) + Send + Sync>,
    icon_path: Option<PathBuf>,
}

impl WinToastNotifier {
    pub fn new<F>(icon_path: Option<PathBuf>, on_action: F) -> Self
    where
        F: Fn(NotifyAction) + Send + Sync + 'static,
    {
        register_aumid_registry(icon_path.as_ref());
        let aumid = HSTRING::from(APP_USER_MODEL_ID);
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(&aumid);
        }
        Self {
            on_action: Arc::new(on_action),
            icon_path,
        }
    }

    pub fn show(&self, notif: &MailNotification) -> Result<()> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let xml_str = build_toast_xml(notif, self.icon_path.as_ref());
        let doc = XmlDocument::new()
            .map_err(|e| PlatformError::Other(format!("XmlDocument::new failed: {e}")))?;
        doc.LoadXml(&HSTRING::from(xml_str))
            .map_err(|e| PlatformError::Other(format!("LoadXml failed: {e}")))?;

        let toast = ToastNotification::CreateToastNotification(&doc)
            .map_err(|e| PlatformError::Other(format!("CreateToastNotification failed: {e}")))?;

        let callback = Arc::clone(&self.on_action);
        let fallback_msg_id = notif.message_id.clone();
        let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_sender, args| {
                if let Some(inspectable) = args {
                    if let Ok(activated) = inspectable.cast::<ToastActivatedEventArgs>() {
                        if let Ok(arg_str) = activated.Arguments() {
                            let s = arg_str.to_string();
                            if let Some(action) = parse_toast_args(&s, &fallback_msg_id) {
                                callback(action);
                                return Ok(());
                            }
                        }
                    }
                }
                callback(NotifyAction::OpenMessage {
                    message_id: fallback_msg_id.clone(),
                });
                Ok(())
            },
        );
        let _ = toast.Activated(&handler);

        let notifier =
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_USER_MODEL_ID))
                .map_err(|e| {
                    PlatformError::Other(format!("CreateToastNotifierWithId failed: {e}"))
                })?;

        notifier
            .Show(&toast)
            .map_err(|e| PlatformError::Other(format!("ToastNotifier::Show failed: {e}")))?;

        Ok(())
    }
}

fn build_toast_xml(notif: &MailNotification, icon_path: Option<&PathBuf>) -> String {
    let icon_elem = icon_path
        .filter(|p| p.exists())
        .map(|p| {
            format!(
                r#"<image placement="appLogoOverride" src="{}"/>"#,
                xml_escape(&p.to_string_lossy())
            )
        })
        .unwrap_or_default();

    let msg_id_escaped = xml_escape(&notif.message_id);
    let body_text = if notif.body_preview.trim().is_empty() {
        notif.subject.as_str()
    } else {
        notif.body_preview.as_str()
    };

    if let Some(code) = &notif.otp_code {
        let code_escaped = xml_escape(code);
        let title_escaped = xml_escape(&format!("[验证码: {code}] {}", notif.sender));
        let body_escaped = xml_escape(&format!("{}\n{}", notif.subject, body_text));
        format!(
            r#"<toast launch="action=open&amp;msg={msg_id_escaped}">
  <visual>
    <binding template="ToastGeneric">
      {icon_elem}
      <text>{title_escaped}</text>
      <text>{body_escaped}</text>
    </binding>
  </visual>
  <actions>
    <action content="复制验证码" arguments="action=copy_otp&amp;code={code_escaped}&amp;msg={msg_id_escaped}" activationType="foreground"/>
    <action content="查看邮件" arguments="action=open&amp;msg={msg_id_escaped}" activationType="foreground"/>
  </actions>
</toast>"#
        )
    } else {
        let title_escaped = xml_escape(&notif.sender);
        let body_escaped = xml_escape(&format!("{}\n{}", notif.subject, body_text));
        format!(
            r#"<toast launch="action=open&amp;msg={msg_id_escaped}">
  <visual>
    <binding template="ToastGeneric">
      {icon_elem}
      <text>{title_escaped}</text>
      <text>{body_escaped}</text>
    </binding>
  </visual>
  <actions>
    <action content="查看邮件" arguments="action=open&amp;msg={msg_id_escaped}" activationType="foreground"/>
  </actions>
</toast>"#
        )
    }
}

fn parse_toast_args(raw: &str, fallback_msg_id: &str) -> Option<NotifyAction> {
    let mut action = "";
    let mut code = "";
    let mut msg_id = fallback_msg_id;
    for pair in raw.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "action" => action = v,
                "code" => code = v,
                "msg" => msg_id = v,
                _ => {}
            }
        }
    }
    match action {
        "copy_otp" if !code.is_empty() => Some(NotifyAction::CopyOtp {
            code: code.to_string(),
            message_id: msg_id.to_string(),
        }),
        "open" => Some(NotifyAction::OpenMessage {
            message_id: msg_id.to_string(),
        }),
        "" => Some(NotifyAction::OpenApp),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_otp_toast_args_works() {
        let act = parse_toast_args("action=copy_otp&code=849201&msg=m123", "m0");
        match act {
            Some(NotifyAction::CopyOtp { code, message_id }) => {
                assert_eq!(code, "849201");
                assert_eq!(message_id, "m123");
            }
            _ => panic!("expected CopyOtp"),
        }
    }
}
