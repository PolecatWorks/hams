RELEASE ?=

CARGO_TARGET = $(if $(RELEASE),target/release,target/debug)
CARGO_BUILD_FLAGS = $(if $(RELEASE),--release,)
SHLIB_EXT = $(if $(filter Darwin,$(shell uname -s)),dylib,so)
LIBHAMS = $(top_builddir)/$(CARGO_TARGET)/libhams.$(SHLIB_EXT)

ACLOCAL_AMFLAGS = -I m4

bin_PROGRAMS = hello_c
hello_c_SOURCES = hello.c
hello_c_CPPFLAGS = -I$(top_build_prefix)hams/target -I$(top_build_prefix)ffi-log2/target
hello_c_LDFLAGS = -lhams -L$(top_builddir)/$(CARGO_TARGET) -Wl,-rpath,$(abs_top_builddir)/$(CARGO_TARGET)
hello_c_DEPENDENCIES = $(LIBHAMS)

$(LIBHAMS):
	cd $(top_srcdir) && cargo build -p hams $(CARGO_BUILD_FLAGS)

check-local: hello_c
	@./hello_c
