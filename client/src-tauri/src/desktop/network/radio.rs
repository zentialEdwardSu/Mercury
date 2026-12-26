use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::NO_ERROR,
        NetworkManagement::WiFi::{
            WLAN_RADIO_STATE, WlanCloseHandle, WlanFreeMemory, WlanOpenHandle, WlanQueryInterface,
            dot11_radio_state_off, wlan_intf_opcode_radio_state,
        },
    },
    core::GUID,
};

// A disconnected station can still use Wi-Fi Direct. Only an explicit off
// state for every PHY rules out the adapter. Unknown states remain usable.
fn all_off(state: &WLAN_RADIO_STATE) -> bool {
    let Some(phys) = state.PhyRadioState.get(..state.dwNumberOfPhys as usize) else {
        return false;
    };
    !phys.is_empty()
        && phys.iter().all(|phy| {
            phy.dot11SoftwareRadioState == dot11_radio_state_off
                || phy.dot11HardwareRadioState == dot11_radio_state_off
        })
}

pub(super) fn is_off(adapter: [u8; 16]) -> bool {
    query_off(adapter) == Some(true)
}

fn query_off(adapter: [u8; 16]) -> Option<bool> {
    let guid = GUID::from_u128(u128::from_be_bytes(adapter));
    let mut handle = null_mut();
    let mut version = 0;
    let mut size = 0;
    let mut data = null_mut();
    // SAFETY: The GUID and output slots are live throughout the calls. The
    // radio opcode returns a WLAN_RADIO_STATE allocation owned by the caller.
    unsafe {
        if WlanOpenHandle(2, null(), &mut version, &mut handle) != NO_ERROR {
            return None;
        }
        let status = WlanQueryInterface(
            handle,
            &guid,
            wlan_intf_opcode_radio_state,
            null(),
            &mut size,
            &mut data,
            null_mut(),
        );
        WlanCloseHandle(handle, null());
        if status != NO_ERROR || data.is_null() {
            return None;
        }
        let off = (size as usize >= size_of::<WLAN_RADIO_STATE>())
            .then(|| all_off(&*data.cast::<WLAN_RADIO_STATE>()));
        WlanFreeMemory(data);
        off
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::NetworkManagement::WiFi::dot11_radio_state_on;

    #[test]
    #[ignore = "requires a connected physical Wi-Fi adapter"]
    fn reads_connected_adapter_without_changing_it() {
        use peer_platform_windows::{WindowsWlanState, windows_ready_wlan_interfaces};
        let interfaces = windows_ready_wlan_interfaces().unwrap();
        let (guid, _) = interfaces
            .iter()
            .find(|(_, state)| **state == WindowsWlanState::Connected)
            .expect("connected Wi-Fi adapter");
        assert_eq!(query_off(*guid), Some(false));
    }

    #[test]
    fn requires_positive_evidence_for_every_phy() {
        let mut state = WLAN_RADIO_STATE::default();
        assert!(!all_off(&state));
        state.dwNumberOfPhys = 1;
        assert!(!all_off(&state));
        state.PhyRadioState[0].dot11SoftwareRadioState = dot11_radio_state_off;
        assert!(all_off(&state));
        state.dwNumberOfPhys = 2;
        assert!(!all_off(&state));
        state.PhyRadioState[1].dot11HardwareRadioState = dot11_radio_state_off;
        assert!(all_off(&state));
        state.PhyRadioState[0].dot11SoftwareRadioState = dot11_radio_state_on;
        state.PhyRadioState[0].dot11HardwareRadioState = dot11_radio_state_on;
        assert!(!all_off(&state));
        state.dwNumberOfPhys = 65;
        assert!(!all_off(&state));
    }
}
