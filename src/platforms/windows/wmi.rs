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

// Значения из Windows SDK. RPC_C_AUTHN_WINNT лежит в Win32::System::Rpc, но
// ради одной константы тянуть отдельную cargo-фичу не хочется, поэтому держим
// локальную копию с понятным именем (было просто "10").
const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

pub struct WmiConnection {
    services: IWbemServices,
    /// Готовый экземпляр входных параметров SetKBLED.
    /// Создаётся один раз, при каждом вызове в него просто кладётся новое Data.
    kb_in_params: IWbemClassObject,
    /// Заранее созданные строки, чтобы не аллоцировать BSTR на каждый кадр.
    kb_method: BSTR,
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

            // 6. Получить класс CLEVO_GET (нужен только как источник сигнатуры
            //    метода, поэтому после подготовки параметров его можно отпустить).
            let mut class_obj: Option<IWbemClassObject> = None;
            services.GetObject(
                &BSTR::from("CLEVO_GET"),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut class_obj),
                None,
            )?;
            let class = class_obj.ok_or_else(|| Error::new(E_FAIL, "CLEVO_GET class not found"))?;

            // 7. ОДИН раз достаём сигнатуру SetKBLED и создаём шаблон параметров.
            let kb_method = BSTR::from(METHOD_KB);
            let mut in_params_def: Option<IWbemClassObject> = None;
            let mut out_params_def: Option<IWbemClassObject> = None;
            class.GetMethod(&kb_method, 0, &mut in_params_def, &mut out_params_def)?;
            let in_params_def = in_params_def
                .ok_or_else(|| Error::new(E_FAIL, "SetKBLED method has no in-params"))?;
            // SpawnInstance создаёт наш собственный объект, который можно
            // переиспользовать: ExecMethod его только читает, а Put обновляет Data.
            let kb_in_params = in_params_def.SpawnInstance(0)?;

            Ok(Self {
                services,
                kb_in_params,
                kb_method,
                data_name: BSTR::from("Data"),
                instance_path: BSTR::from(WMI_INSTANCE),
            })
        }
    }

    pub fn invoke_kb(&self, data: u32) -> Result<()> {
        unsafe {
            // Тип оставлен как i32 (VT_I4), как в исходной рабочей версии:
            // для кодов яркости > i32::MAX WMI корректно трактует те же биты.
            let val = VARIANT::from(data as i32);

            // Единственная изменяемая часть на каждый кадр.
            self.kb_in_params.Put(&self.data_name, 0, &val, 0)?;

            // Сам вызов прошивки
            self.services.ExecMethod(
                &self.instance_path,
                &self.kb_method,
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &self.kb_in_params,
                None,
                None,
            )?;
        }
        Ok(())
    }
}
