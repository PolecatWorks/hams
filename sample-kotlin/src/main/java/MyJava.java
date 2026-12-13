import com.polecatworks.kotlin.samples.CHams;
import com.sun.jna.Pointer;

public class MyJava {
    public String readVersion(CHams hamsLib) {
        Pointer versionPtr = hamsLib.hams_version();
        if (versionPtr == null) {
            throw new IllegalStateException("hams_version returned null");
        }
        try {
            return versionPtr.getString(0);
        } finally {
            hamsLib.hams_version_free(versionPtr);
        }
    }

    public void howdy(CHams hamsLib) {
        System.out.println("Java JNA libhams version: " + readVersion(hamsLib));
    }
}
