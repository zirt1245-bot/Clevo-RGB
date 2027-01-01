// SPDX-License-Identifier: GPL-2.0
#include <linux/fs.h>
#include <linux/init.h>
#include <linux/kernel.h>
#include <linux/miscdevice.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/slab.h>
#include <linux/uaccess.h>
#include <linux/wmi.h>

#include "clevo_ctl_uapi.h"

#define DRIVER_NAME             "clevo_ctl"
#define CLEVO_WMI_METHOD_GUID   "ABBC0F6D-8EA1-11D1-00A0-C90629100000"

MODULE_LICENSE("GPL");
MODULE_AUTHOR("Zohan");
MODULE_DESCRIPTION("Clevo control module using WMI");
MODULE_VERSION("0.3.0");

static DEFINE_MUTEX(clevo_ctl_lock);
static struct wmi_device *clevo_wmi_dev;

/* Выполняет WMI-команду Clevo.
 * cmd  — номер команды, например 0x52 или 0x79;
 * arg  — аргумент команды;
 * result — сюда записывается ответ прошивки.
 */
static int clevo_wmi_exec(struct wmi_device *wdev, u32 cmd, u32 arg,
                          u32 *result)
{
    u32 in_arg = arg;
    struct wmi_buffer in = {
        .length = sizeof(in_arg),
        .data = &in_arg,
    };
    struct wmi_buffer out = {
        .length = 0,
        .data = NULL,
    };
    u32 value = 0;
    int ret;

    ret = wmidev_invoke_method(wdev, 0, cmd, &in, &out, 0);
    if (ret)
        return ret;

    if (out.length >= sizeof(value))
        memcpy(&value, out.data, sizeof(value));

    if (out.length)
        kfree(out.data);

    *result = value;
    return 0;
}

// Основной обработчик ioctl
static long clevo_ctl_ioctl(struct file *file, unsigned int request,
                            unsigned long arg)
{
    struct clevo_ctl_cmd data;
    int ret;

    (void)file;

    switch (request) {
    case CLEVO_CTL_PING:
        if (copy_from_user(&data, (void __user *)arg, sizeof(data)))
            return -EFAULT;

        data.result = data.arg + 1;

        if (copy_to_user((void __user *)arg, &data, sizeof(data)))
            return -EFAULT;

        return 0;

    case CLEVO_CTL_VERSION:
        data = (struct clevo_ctl_cmd){ 0 };
        data.result = CLEVO_CTL_API_VERSION;

        if (copy_to_user((void __user *)arg, &data, sizeof(data)))
            return -EFAULT;

        return 0;

    case CLEVO_CTL_EXEC:
        if (copy_from_user(&data, (void __user *)arg, sizeof(data)))
            return -EFAULT;

        mutex_lock(&clevo_ctl_lock);
        if (!clevo_wmi_dev) {
            mutex_unlock(&clevo_ctl_lock);
            return -ENODEV;
        }

        ret = clevo_wmi_exec(clevo_wmi_dev, data.cmd, data.arg,
                             &data.result);
        mutex_unlock(&clevo_ctl_lock);

        if (ret)
            return ret;

        if (copy_to_user((void __user *)arg, &data, sizeof(data)))
            return -EFAULT;

        return 0;

    default:
        return -ENOTTY;
    }
}

static const struct file_operations clevo_ctl_fops = {
    .owner = THIS_MODULE,
    .unlocked_ioctl = clevo_ctl_ioctl,
};

static struct miscdevice clevo_ctl_misc = {
    .minor = MISC_DYNAMIC_MINOR,
    .name = DRIVER_NAME,
    .fops = &clevo_ctl_fops,
    .mode = 0600,
};

static int clevo_wmi_probe(struct wmi_device *wdev, const void *context)
{
    (void)context;

    mutex_lock(&clevo_ctl_lock);
    clevo_wmi_dev = wdev;
    mutex_unlock(&clevo_ctl_lock);

    dev_info(&wdev->dev, "clevo_ctl: WMI method device ready\n");
    return 0;
}

static void clevo_wmi_remove(struct wmi_device *wdev)
{
    mutex_lock(&clevo_ctl_lock);
    if (clevo_wmi_dev == wdev)
        clevo_wmi_dev = NULL;
    mutex_unlock(&clevo_ctl_lock);

    dev_info(&wdev->dev, "clevo_ctl: WMI method device removed\n");
}

static const struct wmi_device_id clevo_wmi_ids[] = {
    { .guid_string = CLEVO_WMI_METHOD_GUID },
    { }
};
MODULE_DEVICE_TABLE(wmi, clevo_wmi_ids);

static struct wmi_driver clevo_wmi_driver = {
    .driver = {
        .name = "clevo_ctl_wmi",
        .owner = THIS_MODULE,
    },
    .id_table = clevo_wmi_ids,
    .probe = clevo_wmi_probe,
    .remove = clevo_wmi_remove,
};

static int __init clevo_ctl_init(void)
{
    int ret;

    ret = misc_register(&clevo_ctl_misc);
    if (ret) {
        pr_err("clevo_ctl: misc_register failed: %d\n", ret);
        return ret;
    }

    ret = wmi_driver_register(&clevo_wmi_driver);
    if (ret) {
        pr_err("clevo_ctl: wmi_driver_register failed: %d\n", ret);
        misc_deregister(&clevo_ctl_misc);
        return ret;
    }

    pr_info("clevo_ctl: loaded, /dev/%s\n", DRIVER_NAME);
    return 0;
}

static void __exit clevo_ctl_exit(void)
{
    wmi_driver_unregister(&clevo_wmi_driver);
    misc_deregister(&clevo_ctl_misc);
    pr_info("clevo_ctl: unloaded\n");
}

module_init(clevo_ctl_init);
module_exit(clevo_ctl_exit);
