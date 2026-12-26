use windows::{
    core::{Error, Result, BSTR, VARIANT},
    Win32::{
        Foundation::{E_FAIL, RPC_E_CHANGED_MODE, RPC_E_TOO_LATE},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket,
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, EOAC_NONE,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY, RPC_C_IMP_LEVEL_IMPERSONATE,
            },
            Wmi::{
                IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_GENERIC_FLAG_TYPE,
            },
        },
    },
};

const WMI_NAMESPACE: &str = r"root\WMI";
const WMI_INSTANCE: &str = r"CLEVO_GET.InstanceName='ACPI\PNP0C14\0_0'";
const METHOD_KB: &str = "SetKBLED";
const METHOD_PERF: &str = "SystemControlFunction";
const OPT_SUB_SET_PERF_PROF: u32 = 0x19;

// Значения из Windows SDK. RPC_C_AUTHN_WINNT лежит в Win32::System::Rpc, но
// ради одной константы тянуть отдельную cargo-фичу не хочется, поэтому держим
// локальную копию с понятным именем (было просто "10").
const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

struct WmiMethod {
    method: BSTR,
    /// Готовый экземпляр входных параметров с Data.
    /// Создаётся один раз, при каждом вызове в него просто кладётся новое значение.
    in_params: IWbemClassObject,
}

pub struct WmiConnection {
    services: IWbemServices,
    kb: WmiMethod,
    perf: Option<WmiMethod>,
    data_name: BSTR,
    instance_path: BSTR,
}

impl WmiConnection {
    pub fn new() -> Result<Self> {
        unsafe {
            // 1. Инициализация COM.
            // RPC_E_CHANGED_MODE означает, что COM уже инициализирован в другом
            // режиме — это не повод падать, просто продолжаем.
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return Err(hr.into());
            }

            // 2. Инициализация безопасности COM — обязательно для WMI.
            // RPC_E_TOO_LATE = безопасность уже настроена ранее, это норма.
            if let Err(err) = CoInitializeSecurity(
                None,                          // pSecDesc
                -1,                            // cAuthSvc (-1 = default)
                None,                          // asAuthSvc
                None,                          // pReserved1
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY, // dwAuthnLevel
                RPC_C_IMP_LEVEL_IMPERSONATE,   // dwImpLevel
                None,                          // pAuthList
                EOAC_NONE,                     // dwCapabilities
                None,                          // pReserved3
            ) {
                if err.code() != RPC_E_TOO_LATE {
                    return Err(err);
                }
            }

            // 3. Создать WMI locator
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;

            // 4. Подключиться к root\WMI
            let services = locator.ConnectServer(
                &BSTR::from(WMI_NAMESPACE),
                None,
                None,
                None,
                0,
                None,
                None,
            )?;

            // 5. Установить прокси безопасность на services
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT, // было магическое 10
                RPC_C_AUTHZ_NONE,
                None,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;

            // 6. Получить класс CLEVO_GET (нужен только как источник сигнатур
            //    методов, поэтому после подготовки параметров его можно отпустить).
            let mut class_obj: Option<IWbemClassObject> = None;
            services.GetObject(
                &BSTR::from("CLEVO_GET"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut class_obj),
                None,
            )?;
            let class = class_obj.ok_or_else(|| Error::new(E_FAIL, "CLEVO_GET class not found"))?;

            // 7. ОДИН раз достаём сигнатуры методов и создаём шаблоны параметров.
            let kb = Self::prepare_method(&class, METHOD_KB)?;
            // Метод профиля может отсутствовать на части моделей — не ломаем
            // из-за него управление подсветкой.
            let perf = Self::prepare_method(&class, METHOD_PERF).ok();

            Ok(Self {
                services,
                kb,
                perf,
                data_name: BSTR::from("Data"),
                instance_path: BSTR::from(WMI_INSTANCE),
            })
        }
    }

    fn prepare_method(class: &IWbemClassObject, method_name: &str) -> Result<WmiMethod> {
        unsafe {
            let method = BSTR::from(method_name);
            let mut in_params_def: Option<IWbemClassObject> = None;
            let mut out_params_def: Option<IWbemClassObject> = None;
            class.GetMethod(&method, 0, &mut in_params_def, &mut out_params_def)?;
            let in_params_def = in_params_def.ok_or_else(|| {
                Error::new(E_FAIL, format!("{} method has no in-params", method_name))
            })?;
            // SpawnInstance создаёт наш собственный объект, который можно
            // переиспользовать: ExecMethod его только читает, а Put обновляет Data.
            let in_params = in_params_def.SpawnInstance(0)?;
            Ok(WmiMethod { method, in_params })
        }
    }

    fn invoke_method(&self, method: &WmiMethod, data: u32) -> Result<()> {
        unsafe {
            // Тип оставлен как i32 (VT_I4), как в исходной рабочей версии:
            // для кодов яркости > i32::MAX WMI корректно трактует те же биты.
            let val = VARIANT::from(data as i32);

            // Единственная изменяемая часть на каждый вызов.
            method.in_params.Put(&self.data_name, 0, &val, 0)?;

            // Сам вызов прошивки
            self.services.ExecMethod(
                &self.instance_path,
                &method.method,
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &method.in_params,
                None,
                None,
            )?;
        }
        Ok(())
    }

    pub fn invoke_kb(&self, data: u32) -> Result<()> {
        self.invoke_method(&self.kb, data)
    }

    pub fn invoke_perf_profile(&self, profile: u32) -> Result<()> {
        let method = self.perf.as_ref().ok_or_else(|| {
            Error::new(E_FAIL, format!("{} method is not available", METHOD_PERF))
        })?;
        let data = perf_profile_data(profile);
        self.invoke_method(method, data)
    }
}

fn perf_profile_data(profile: u32) -> u32 {
    (OPT_SUB_SET_PERF_PROF << 24) | profile
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_profile_packs_subcommand_in_high_byte() {
        assert_eq!(perf_profile_data(0), 0x1900_0000);
        assert_eq!(perf_profile_data(1), 0x1900_0001);
        assert_eq!(perf_profile_data(2), 0x1900_0002);
        assert_eq!(perf_profile_data(3), 0x1900_0003);
    }
}

/* Clevo-RGB (Get-CimClass -Namespace root/WMI -ClassName CLEVO_GET).CimClassMethods.Name
GetEvent
Package1
Package2
Package3
GetRadioStateForWirless
GetPowerStateForCamera
GetPowerStateForBluetooth
GetSRSState
GetTouchPadState
GetPowerStateFor3G
GetPowerStateForODD
GetECLiveInfo
PackageReadEC
PackageWriteEC
GetVGA2tempThermalIC
GetCPUPerformance
GetCPUFANControl
GetXMP
SetAirplaneOsd
SetTenKey
ResetUsbHub
SetEmailLEDOFF
SetEmailLEDON
SetCPUPerformance
SetCPUFANControl
SetLCDAutoDimmer
SetWLan
SetBT
SetCamera
SetGPIO12
SetWhiteLedKB
SetYearMonth
SetDayHour
SetTP
SetupRotationdegree
ReturnHDTemp
ReturnPopupMode
SetRFID
SetGPS
SetBarCode
SetVolumeLED
SetXPBrightness
Set3G
SetColorKey
SetSensor
SetEnergyStar
SetOS
SetNVIDIA
SetMuteButton
SetDocking
SetMenu
EmulatedButton
USB
LightSensor
SetBrightnessLevel
SetBacklightOff
SetKBLED
SetFanDuty
SetFanAutoDuty
SetECResumerTimer
SetH2RAMIndex
SetCCDLED
TalkECVolume
WritetH2RAM
TalkECTime
GetChargingStatus
TalkBIOS3G
SystemControlFunction
BiosSpecialFeature
GetBatteryDesignCpacity
GetBatteryAverageTimeToFullCharge
GetBatteryAverageTimeToEmpty
GetCPUFANDuty
GetVGA1FANDuty
GetVGA2FANDuty
GetFANCount
GetBoardId
GetOem1
GetLCDResolution
GetHDMIport
GetWhiteLedKB
GetGSensorMode
GetHDPollingTime
GetRFID
GetECData
GetBarCode
GetBIOS_SF
GetVolumeLED
GetCurrentBrightness
GetAP
SetFactoryMode
OS_S3_S4
RapidStarMode
GetACmA
GetDCmAmV
BIOS_special_feature_list
GetLux
Aero
GetTP_SW
GetFanStatus
RapidStar
Fan1Info
Fan2Info
Fan3Info
Fan4Info
GetFan12RPM
GetFan34RPM
GetH2RAMData
AirplaneButton */
