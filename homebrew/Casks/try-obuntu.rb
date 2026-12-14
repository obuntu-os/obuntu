cask "try-obuntu" do
  arch arm: "arm64"

  version :latest
  sha256 :no_check

  url "https://github.com/Jordan-Hall/obuntu/releases/download/rolling/Try-Obuntu-macOS-arm64.dmg",
      verified: "github.com/Jordan-Hall/obuntu/"
  name "Try Obuntu"
  desc "Native Apple Silicon Virtualization.framework runner for Obuntu 26.04.1 LTS"
  homepage "https://jordan-hall.github.io/obuntu/"

  depends_on arch: :arm64
  depends_on macos: ">= :sonoma"

  app "Try Obuntu.app"

  postflight do
    # Remove browser/download quarantine flag so the ad-hoc signed open-source binary launches cleanly
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Try Obuntu.app"],
                   sudo: false
  end

  zap trash: [
    "~/Library/Application Support/TryObuntu",
    "~/Library/Caches/uk.co.obuntu.try",
  ]
end
