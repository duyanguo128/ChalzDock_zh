use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_D, VK_LWIN,
};

/// 模拟按下 Win+D,触发系统原生"显示桌面";再按一次即可恢复所有窗口。
/// 走系统原生热键,行为与任务栏"显示桌面"完全一致,不需要自行枚举/恢复窗口。
pub fn show_desktop() -> bool {
    let down: [VIRTUAL_KEY; 2] = [VK_LWIN, VK_D];
    let up: [VIRTUAL_KEY; 2] = [VK_D, VK_LWIN];

    let mut inputs: Vec<INPUT> = Vec::with_capacity(4);
    for vk in down {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYBD_EVENT_FLAGS::default(),
                    ..Default::default()
                },
            },
        });
    }
    for vk in up {
        inputs.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        });
    }

    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    sent == inputs.len() as u32
}
