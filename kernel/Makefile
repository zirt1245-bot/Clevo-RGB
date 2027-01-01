ifneq ($(KERNELRELEASE),)
obj-m := clevo_ctl_module.o
clevo_ctl_module-objs := clevo_ctl_main.o
else
KDIR ?= /lib/modules/$(shell uname -r)/build
PWD  := $(shell pwd)

all:
	$(MAKE) -C $(KDIR) M=$(PWD) LLVM=1 modules

clean:
	$(MAKE) -C $(KDIR) M=$(PWD) LLVM=1 clean

compdb:
	mkdir -p .zed
	bear --output .zed/compile_commands.json -- $(MAKE) -C /lib/modules/$(shell uname -r)/build M=$(PWD) LLVM=1 modules
endif
