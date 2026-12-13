RELEASE ?=

CARGO_TARGET = $(if $(RELEASE),target/release,target/debug)
CARGO_BUILD_FLAGS = $(if $(RELEASE),--release,)
SHLIB_EXT = $(if $(filter Darwin,$(shell uname -s)),dylib,so)
LIBHAMS = $(top_builddir)/$(CARGO_TARGET)/libhams.$(SHLIB_EXT)

$(LIBHAMS):
	cd $(top_srcdir) && cargo build -p hams $(CARGO_BUILD_FLAGS)

node_modules: package.json package-lock.json
	@npm ci
	@touch node_modules

dist/src/cli.js: src/cli.ts src/hams.ts src/commands/start.ts src/commands/greet.ts | node_modules
	@npm run build

clean-local:
	@rm -rf dist
	@rm -rf node_modules

check-local: $(LIBHAMS) | node_modules
	HAMS_LIB_PATH=$(abs_top_builddir)/$(CARGO_TARGET)/libhams.$(SHLIB_EXT) npm test
