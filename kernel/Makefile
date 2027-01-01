ifneq ($(KERNELRELEASE),)
obj-m := clevo_ctl_module.o
clevo_ctl_module-objs := clevo_ctl_main.o
else
KDIR ?= /lib/modules/$(shell uname -r)/build
PWD  := $(shell pwd)
LLVM_FLAG ?= $(shell grep -q '^CONFIG_CC_IS_CLANG=y' "$(KDIR)/.config" 2>/dev/null && echo LLVM=1)

all:
	$(MAKE) -C $(KDIR) M=$(PWD) $(LLVM_FLAG) modules

clean:
	$(MAKE) -C $(KDIR) M=$(PWD) $(LLVM_FLAG) clean

compdb:
	mkdir -p .zed
	bear --output .zed/compile_commands.json -- $(MAKE) -C $(KDIR) M=$(PWD) $(LLVM_FLAG) modules
endif
