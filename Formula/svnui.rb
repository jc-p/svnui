class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.9.2/svnui-0.9.2-x86_64-apple-darwin.tar.gz"
  sha256 "b689ff95b6b5ef0553d2250573b4a6086507d11c8c29c3c8550fd6e23c833c16"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.9.2/svnui-0.9.2-aarch64-apple-darwin.tar.gz"
      sha256 "f389bddc77b25a1067d7be640b719012ee1e438386b14f58c5bf218811a95c76"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.9.2", shell_output("#{bin}/svnui --version")
  end
end
