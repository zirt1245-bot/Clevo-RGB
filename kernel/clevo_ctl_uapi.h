// SPDX-License-Identifier: GPL-2.0
#ifndef CLEVO_CTL_UAPI_H
#define CLEVO_CTL_UAPI_H

#include <linux/ioctl.h>
#include <linux/types.h>

/* Магическое число ioctl. Выбрано произвольно для нашего устройства. */
#define CLEVO_CTL_IOC_MAGIC 0xC7

/* Общая структура для всех команд. Размер 16 байт и не меняется. */
struct clevo_ctl_cmd {
    __u32 cmd;      /* номер команды Clevo (позже: 0x67, 0x79 и т.д.) */
    __u32 arg;      /* аргумент команды */
    __u32 result;   /* результат от ядра */
    __u32 reserved; /* выравнивание / запас на будущее */
};

/* PING: userspace передаёт arg, ядро возвращает result = arg + 1 */
#define CLEVO_CTL_PING \
    _IOWR(CLEVO_CTL_IOC_MAGIC, 0x00, struct clevo_ctl_cmd)

/* EXEC: выполнить WMI-команду Clevo.
* Вход: cmd, arg. Выход: result.
*/
#define CLEVO_CTL_EXEC \
    _IOWR(CLEVO_CTL_IOC_MAGIC, 0x02, struct clevo_ctl_cmd)

/* VERSION: ядро возвращает версию ABI */
#define CLEVO_CTL_VERSION \
    _IOR(CLEVO_CTL_IOC_MAGIC, 0x01, struct clevo_ctl_cmd)

#define CLEVO_CTL_API_VERSION 1

#endif /* CLEVO_CTL_UAPI_H */
