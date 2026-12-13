RELEASE ?=

CARGO_TARGET = $(if $(RELEASE),target/release,target/debug)
CARGO_BUILD_FLAGS = $(if $(RELEASE),--release,)
SHLIB_EXT = $(if $(filter Darwin,$(shell uname -s)),dylib,so)
LIBHAMS = $(top_builddir)/$(CARGO_TARGET)/libhams.$(SHLIB_EXT)

$(LIBHAMS):
	cd $(top_srcdir) && cargo build -p hams $(CARGO_BUILD_FLAGS)

clean-local:
	@mvn clean

check-local: $(LIBHAMS)
	mvn test -Djna.library.path=$(abs_top_builddir)/$(CARGO_TARGET)
