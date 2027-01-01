// SPDX-License-Identifier: GPL-2.0
/*
 * TEST ONLY. Never load this on a real computer.
 *
 * An imitation NVIDIA GPU for virtual machines: a virtual PCI bus with a PCIe
 * port, and behind it a display and an audio function with NVIDIA's IDs. A
 * driver called "nvidia" provides the same device nodes and /proc files as the
 * real one. It falls asleep (D3cold) when unused, and the kernel wakes it for
 * the same reasons. It lets hidedgpu run completely, as root, on real kernels.
 */
#include <linux/delay.h>
#include <linux/fs.h>
#include <linux/module.h>
#include <linux/pci.h>
#include <linux/pm_runtime.h>
#include <linux/proc_fs.h>
#include <linux/seq_file.h>
#include <linux/version.h>
#include <drm/drm_drv.h>
#include <drm/drm_file.h>
#include <drm/drm_ioctl.h>

#define NVIDIA_MAJOR 195
#define CAP 0x40 /* PCI Express capability */

struct function {
	unsigned int devfn;
	bool behind_port;
	u8 config[256];
};

static struct function functions[] = {
	{ .devfn = PCI_DEVFN(1, 0) },
	{ .devfn = PCI_DEVFN(0, 0), .behind_port = true },
	{ .devfn = PCI_DEVFN(0, 1), .behind_port = true },
};
#define PORT (&functions[0])

static void put16(u8 *c, int at, u16 v) { c[at] = v; c[at + 1] = v >> 8; }
static void put32(u8 *c, int at, u32 v) { put16(c, at, v); put16(c, at + 2, v >> 16); }

static void describe(struct function *f, u16 vendor, u16 device, u32 class, u8 header, int type)
{
	u8 *c = f->config;

	put16(c, PCI_VENDOR_ID, vendor);
	put16(c, PCI_DEVICE_ID, device);
	put16(c, PCI_STATUS, PCI_STATUS_CAP_LIST);
	put32(c, PCI_CLASS_REVISION, class << 8 | 0xa1);
	c[PCI_HEADER_TYPE] = header;
	c[PCI_CAPABILITY_LIST] = CAP;
	c[CAP] = PCI_CAP_ID_EXP;
	put16(c, CAP + PCI_EXP_FLAGS, 2 | type << 4);
	put32(c, CAP + PCI_EXP_LNKCAP, 16 << 4 | 3); /* 16 lanes, 8 GT/s */
	put16(c, CAP + PCI_EXP_LNKSTA, 16 << 4 | 3);
}

static struct function *lookup(struct pci_bus *bus, unsigned int devfn)
{
	u8 behind = PORT->config[PCI_SECONDARY_BUS];
	int i;

	for (i = 0; i < ARRAY_SIZE(functions); i++) {
		struct function *f = &functions[i];

		if (f->devfn == devfn &&
		    (f->behind_port ? behind && bus->number == behind : pci_is_root_bus(bus)))
			return f;
	}
	return NULL;
}

static int config_read(struct pci_bus *bus, unsigned int devfn, int where, int size, u32 *value)
{
	struct function *f = lookup(bus, devfn);
	int i;

	*value = ~0;
	if (!f)
		return PCIBIOS_DEVICE_NOT_FOUND;
	if (where + size > sizeof(f->config))
		return PCIBIOS_SUCCESSFUL;
	*value = 0;
	for (i = 0; i < size; i++)
		*value |= (u32)f->config[where + i] << 8 * i;
	return PCIBIOS_SUCCESSFUL;
}

static bool writable(struct function *f, int at)
{
	return at == PCI_COMMAND || at == PCI_COMMAND + 1 || at == PCI_INTERRUPT_LINE ||
	       (f == PORT && at >= PCI_PRIMARY_BUS && at <= PCI_SEC_LATENCY_TIMER);
}

static int config_write(struct pci_bus *bus, unsigned int devfn, int where, int size, u32 value)
{
	struct function *f = lookup(bus, devfn);
	int i;

	if (!f)
		return PCIBIOS_DEVICE_NOT_FOUND;
	for (i = 0; i < size; i++)
		if (writable(f, where + i))
			f->config[where + i] = value >> 8 * i;
	return PCIBIOS_SUCCESSFUL;
}

static struct pci_ops config_ops = { .read = config_read, .write = config_write };

/* ------------------------------------------------------------- the driver */

static struct pci_dev *gpu;

/* Opening a node starts the GPU, as with the real driver. */
static int node_open(struct inode *inode, struct file *file)
{
	struct pci_dev *pdev = pci_dev_get(READ_ONCE(gpu));

	if (pdev) {
		pm_runtime_get_sync(&pdev->dev);
		pm_runtime_mark_last_busy(&pdev->dev);
		pm_runtime_put_autosuspend(&pdev->dev);
		pci_dev_put(pdev);
	}
	return 0;
}
static const struct file_operations node_fops = { .owner = THIS_MODULE, .open = node_open };

static const struct file_operations drm_fops = {
	.owner = THIS_MODULE,
	.open = drm_open,
	.release = drm_release,
	.unlocked_ioctl = drm_ioctl,
	.compat_ioctl = drm_compat_ioctl,
	.llseek = noop_llseek,
#ifdef FOP_UNSIGNED_OFFSET
	.fop_flags = FOP_UNSIGNED_OFFSET,
#endif
};

static const struct drm_driver drm = {
	.driver_features = DRIVER_RENDER,
	.fops = &drm_fops,
	.name = "nvidia-drm",
	.desc = "imitation for tests",
#if LINUX_VERSION_CODE < KERNEL_VERSION(6, 14, 0)
	.date = "20270101",
#endif
	.major = 0,
};

static struct proc_dir_entry *proc_root, *proc_gpus;

static int information_show(struct seq_file *m, void *v)
{
	seq_puts(m, "Model: \t\t NVIDIA GeForce RTX 4060 Laptop GPU\nDevice Minor: \t 0\n");
	return 0;
}

static int power_show(struct seq_file *m, void *v)
{
	seq_puts(m, "Runtime D3 status:          Enabled (fine-grained)\n");
	return 0;
}

static int fall_asleep(struct device *dev)
{
	struct pci_dev *pdev = to_pci_dev(dev);

	pci_save_state(pdev);
	pdev->current_state = PCI_D3cold;
	return 0;
}

static int get_up(struct device *dev) { return 0; }
static const struct dev_pm_ops power = { SET_RUNTIME_PM_OPS(fall_asleep, get_up, NULL) };

static int probe(struct pci_dev *pdev, const struct pci_device_id *id)
{
	struct drm_device *dev = drm_dev_alloc(&drm, &pdev->dev);
	struct proc_dir_entry *dir;
	int err;

	if (IS_ERR(dev))
		return PTR_ERR(dev);
	err = drm_dev_register(dev, 0);
	if (err) {
		drm_dev_put(dev);
		return err;
	}
	pci_set_drvdata(pdev, dev);
	dir = proc_mkdir(pci_name(pdev), proc_gpus);
	proc_create_single("information", 0444, dir, information_show);
	proc_create_single("power", 0444, dir, power_show);

	WRITE_ONCE(gpu, pdev);
	pm_runtime_set_autosuspend_delay(&pdev->dev, 1000);
	pm_runtime_use_autosuspend(&pdev->dev);
	pm_runtime_allow(&pdev->dev);
	pm_runtime_mark_last_busy(&pdev->dev);
	pm_runtime_put_autosuspend(&pdev->dev);
	return 0;
}

static void remove(struct pci_dev *pdev)
{
	struct drm_device *dev = pci_get_drvdata(pdev);

	WRITE_ONCE(gpu, NULL);
	pm_runtime_get_sync(&pdev->dev);
	pm_runtime_forbid(&pdev->dev);
	pm_runtime_dont_use_autosuspend(&pdev->dev);
	remove_proc_subtree(pci_name(pdev), proc_gpus);
	drm_dev_unplug(dev);
	drm_dev_put(dev);
}

static const struct pci_device_id ids[] = { { PCI_DEVICE(PCI_VENDOR_ID_NVIDIA, 0x28e0) }, {} };
static struct pci_driver driver = {
	.name = "nvidia",
	.id_table = ids,
	.probe = probe,
	.remove = remove,
	.driver.pm = pm_ptr(&power),
};

/* ---------------------------------------------------------------- the bus */

static struct pci_sysdata sysdata = { .domain = 0x10000, .node = NUMA_NO_NODE };
static struct resource bus_numbers = { .name = "fake GPU", .start = 0, .end = 255, .flags = IORESOURCE_BUS };
static struct pci_bus *root;
static int uvm_major;

static int __init fake_init(void)
{
	LIST_HEAD(resources);
	int err;

	describe(&functions[0], PCI_VENDOR_ID_INTEL, 0x1901, 0x060400, PCI_HEADER_TYPE_BRIDGE, PCI_EXP_TYPE_ROOT_PORT);
	describe(&functions[1], PCI_VENDOR_ID_NVIDIA, 0x28e0, 0x030000, 0x80, PCI_EXP_TYPE_ENDPOINT);
	describe(&functions[2], PCI_VENDOR_ID_NVIDIA, 0x22be, 0x040300, 0x80, PCI_EXP_TYPE_ENDPOINT);

	err = register_chrdev(NVIDIA_MAJOR, "nvidia", &node_fops);
	if (err)
		return err;
	uvm_major = register_chrdev(0, "nvidia-uvm", &node_fops);
	proc_root = proc_mkdir("driver/nvidia", NULL);
	proc_gpus = proc_mkdir("gpus", proc_root);
	err = pci_register_driver(&driver);
	if (err)
		goto undo;

	pci_add_resource(&resources, &bus_numbers);
	pci_add_resource(&resources, &ioport_resource);
	pci_add_resource(&resources, &iomem_resource);
	pci_lock_rescan_remove();
	root = pci_create_root_bus(NULL, 0, &config_ops, &sysdata, &resources);
	if (root) {
		pci_scan_child_bus(root);
		pci_bus_add_devices(root);
	}
	pci_unlock_rescan_remove();
	if (root)
		return 0;
	pci_free_resource_list(&resources);
	pci_unregister_driver(&driver);
	err = -ENODEV;
undo:
	proc_remove(proc_root);
	unregister_chrdev(uvm_major, "nvidia-uvm");
	unregister_chrdev(NVIDIA_MAJOR, "nvidia");
	return err;
}
/* No exit function: the module stays until the virtual machine stops. */
module_init(fake_init);

MODULE_DESCRIPTION("Imitation NVIDIA GPU for testing hidedgpu in virtual machines");
MODULE_LICENSE("GPL");
